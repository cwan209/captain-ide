import {
  CaptainError,
  METHODS,
  idMatches,
  newId,
  type Actor,
  type Ask,
  type CaptainMessage,
  type CaptainMode,
  type CallOptions,
  type ConfirmRequest,
  type Connector,
  type DisplayState,
  type Event,
  type EventType,
  type MethodName,
  type ParamsOf,
  type ParsedParamsOf,
  type Plan,
  type ResultOf,
  type Run,
  type RunState,
  type Subscription,
  type Task,
  type TaskNode,
  type TerminalChannel,
  type TerminalSize,
  type Topic,
  type Transport,
  type TransportStatus,
} from '@captain/protocol';
import { FakePty, bootScript, headlessScript } from './fakePty.ts';
import { defaultFixtures, type Fixtures } from './fixtures.ts';

export interface MockOptions {
  fixtures?: Fixtures;
  /** Delay of every call and of terminal output steps; 0 in unit tests. */
  latencyMs?: number;
  /** Answer to Transport.confirm. Default: yes. */
  confirm?: (req: ConfirmRequest) => boolean;
  now?: () => Date;
}

export interface MockTransport extends Transport {
  /** Every call made, for tests. */
  readonly calls: { method: MethodName; params: unknown; opts: CallOptions | undefined }[];
  /** Pretend the daemon went away (or came back). */
  setStatus(status: TransportStatus): void;
}

const LIVE: ReadonlySet<RunState> = new Set([
  'queued',
  'starting',
  'working',
  'idle',
  'waiting_permission',
  'stuck',
]);

type Handlers = { [M in MethodName]?: (params: ParsedParamsOf<M>) => ResultOf<M> };

/**
 * An in-memory stand-in for the daemon, so the UI can be built and tested before lines A–C land.
 * It validates params and results against the method table, so it can't drift from the protocol
 * silently. Its derivations (display state, badges) are simple stand-ins for core's.
 */
export function createMockTransport(options: MockOptions = {}): MockTransport {
  const fx = structuredClone(options.fixtures ?? defaultFixtures());
  const latency = options.latencyMs ?? 0;
  const now = options.now ?? (() => new Date());
  const tasks = new Map(fx.tasks.map((t) => [t.id, t]));
  const runs = new Map(fx.runs.map((r) => [r.id, r]));
  const asks = new Map(fx.asks.map((a) => [a.id, a]));
  const deps = [...fx.deps];
  const threads = fx.comments ?? [];
  const plans = new Map<string, Plan>();
  // Captain: its run lives with the others so the terminal works; messages are the dock rows.
  let captainRunId: Run['id'] | null = fx.captain?.run.id ?? null;
  if (fx.captain !== null) runs.set(fx.captain.run.id, fx.captain.run);
  const captainMessages: CaptainMessage[] = [...(fx.captain?.messages ?? [])];
  let captainMode: CaptainMode = fx.captain === null ? 'off' : 'headless';
  const events: Event[] = [];
  const subscribers = new Set<{ topics: readonly Topic[]; cb: (e: Event) => void }>();
  const statusListeners = new Set<(s: TransportStatus) => void>();
  let status: TransportStatus = { state: 'connected', actor: 'user', daemonEpoch: 1 };
  const calls: MockTransport['calls'] = [];
  const ptys = new Map<string, FakePty>();

  const ts = () => now().toISOString();

  function emit(
    type: EventType,
    entityId: string,
    payload: Record<string, unknown>,
    actor: Actor = 'user',
  ) {
    const entity = type.slice(0, type.indexOf('.')) as Event['entity'];
    const event: Event = {
      seq: events.length + 1,
      ts: ts(),
      actor,
      type,
      entity,
      entityId,
      payload,
      cmdId: null,
    };
    events.push(event);
    for (const s of subscribers) {
      if (s.topics.some((t) => t === entity || t === `${entity}:${entityId}`)) {
        queueMicrotask(() => {
          s.cb(event);
        });
      }
    }
  }
  for (const n of fx.notes ?? [])
    emit('task.logged', n.taskId, { kind: 'note', text: n.text }, 'system');

  // --- lookups ---------------------------------------------------------------------------------

  function resolve<T extends { id: string }>(map: Map<string, T>, ref: string, kind: string): T {
    const hits = [...map.values()].filter((v) => v.id === ref || idMatches(v.id, ref));
    const [first, second] = hits;
    if (first === undefined) throw new CaptainError('not_found', `no ${kind} ${ref}`);
    if (second !== undefined) throw new CaptainError('ambiguous_id', `${ref} matches several`);
    return first;
  }
  const getTask = (ref: string) => resolve(tasks, ref, 'task');
  const getRun = (ref: string) => resolve(runs, ref, 'run');

  const childrenOf = (id: string | null) =>
    [...tasks.values()]
      .filter((t) => t.parentId === id && t.archivedAt === null)
      .sort((a, b) => a.ord - b.ord);

  function descendants(id: string): Task[] {
    const out: Task[] = [];
    for (const c of childrenOf(id)) out.push(c, ...descendants(c.id));
    return out;
  }

  const runsOf = (taskId: string) =>
    [...runs.values()]
      .filter((r) => r.taskId === taskId)
      .sort((a, b) => b.createdAt.localeCompare(a.createdAt));

  const liveRun = (taskId: string) => runsOf(taskId).find((r) => LIVE.has(r.state)) ?? null;

  function displayState(t: Task): DisplayState {
    if (t.archivedAt !== null) return 'archived';
    if (t.phase === 'draft') return 'draft';
    switch (t.intent) {
      case 'done':
      case 'cancelled':
      case 'verify':
      case 'blocked':
        return t.intent;
      case 'todo':
        break;
    }
    if (liveRun(t.id) !== null) return 'running';
    if (runsOf(t.id)[0]?.state === 'errored') return 'failed';
    const blocked = deps.some(
      (d) => d.blockedId === t.id && tasks.get(d.blockerId)?.intent !== 'done',
    );
    return blocked ? 'todo' : 'ready';
  }

  function node(t: Task): TaskNode {
    const sub = descendants(t.id);
    const states = sub.map(displayState);
    const ids = new Set([t.id, ...sub.map((s) => s.id)]);
    const state = displayState(t);
    return {
      ...t,
      displayState: state,
      ready: state === 'ready',
      wave: null,
      onCriticalPath: false,
      currentRunId: liveRun(t.id)?.id ?? null,
      childCount: childrenOf(t.id).length,
      verdict: null,
      badges: {
        total: sub.length,
        done: states.filter((s) => s === 'done').length,
        running: states.filter((s) => s === 'running').length,
        failed: states.filter((s) => s === 'failed').length,
        asksForUser: [...asks.values()].filter(
          (a) =>
            a.state === 'open' && a.routeTo === 'user' && a.taskId !== null && ids.has(a.taskId),
        ).length,
        costUsd: [...runs.values()]
          .filter((r) => r.taskId !== null && ids.has(r.taskId))
          .reduce((n, r) => n + (r.costUsd ?? 0), 0),
        costIsEstimate: [...runs.values()].some(
          (r) => r.taskId !== null && ids.has(r.taskId) && r.costIsEstimate,
        ),
        ownCostUsd: [...runs.values()]
          .filter((r) => r.taskId === t.id)
          .reduce((n, r) => n + (r.costUsd ?? 0), 0),
      },
    };
  }

  function touch(t: Task, patch: Partial<Task>): Task {
    const next = { ...t, ...patch, version: t.version + 1, updatedAt: ts() };
    tasks.set(t.id, next);
    return next;
  }

  // --- runs and their fake terminals -----------------------------------------------------------

  function ptyFor(run: Run): FakePty {
    let pty = ptys.get(run.id);
    if (pty === undefined) {
      pty = new FakePty(() => runs.get(run.id)?.takenOver === true);
      ptys.set(run.id, pty);
      // Fixture runs that are already live start with a screen full of output.
      if (LIVE.has(run.state)) for (const line of bootScript(run)) pty.emit(line);
    }
    return pty;
  }

  function setRunState(run: Run, state: RunState, extra: Partial<Run> = {}): Run {
    const next: Run = { ...run, ...extra, state };
    runs.set(run.id, next);
    emit('run.state_changed', run.id, { from: run.state, to: state, taskId: run.taskId });
    return next;
  }

  function startRun(task: Task, p: ParsedParamsOf<'run.start'>): Run {
    if (liveRun(task.id) !== null) {
      throw new CaptainError('conflict', 'task already has a live run', 'Stop it first.');
    }
    const id = newId('run') as Run['id'];
    const run: Run = {
      id,
      taskId: task.id,
      role: p.role ?? 'worker',
      adapter: 'claude-code',
      model: p.model ?? task.model ?? 'sonnet',
      effort: p.effort ?? task.effort,
      cwd: `/Users/you/repos/captain-ide/.captain/worktrees/${task.id.slice(-8)}`,
      sessionRef: null,
      resumedFrom: null,
      state: 'starting',
      confidence: 'certain',
      takenOver: false,
      lastSignal: null,
      lastSignalAt: null,
      tokensIn: 0,
      tokensOut: 0,
      costUsd: null,
      costIsEstimate: true,
      ctxTokens: null,
      ctxWindow: 200_000,
      ctxPct: null,
      diffStat: null,
      exitCode: null,
      createdAt: ts(),
      startedAt: ts(),
      endedAt: null,
    };
    runs.set(id, run);
    emit('run.created', id, { taskId: task.id });
    const pty = ptyFor(run);
    const step = Math.max(latency * 3, 1);
    setTimeout(() => {
      const current = runs.get(id);
      if (current?.state === 'starting') setRunState(current, 'working', { lastSignal: 'Start' });
    }, step);
    pty.play(bootScript(run), step, () => {
      const current = runs.get(id);
      if (current?.state === 'working') {
        setRunState(current, 'idle', {
          lastSignal: 'Stop',
          lastSignalAt: ts(),
          tokensIn: 48_000,
          tokensOut: 6_200,
          costUsd: 0.31,
          ctxPct: 24,
        });
      }
    });
    return run;
  }

  const connectors = new Map<string, Connector>();
  const getConnector = (name: string): Connector => {
    const c = connectors.get(name);
    if (c === undefined) throw new CaptainError('not_found', `no connector ${name}`);
    return c;
  };

  // --- method handlers -------------------------------------------------------------------------

  const handlers: Handlers = {
    'system.repos': () => ({
      workspace: '/Users/you/repos/captain-ide',
      workspaceIsRepo: true,
      repos: [],
    }),
    'system.whoami': () => ({
      actor: 'user',
      kind: 'user',
      runId: null,
      taskId: null,
      scopeRootId: null,
      allowedMethods: Object.keys(METHODS),
      limits: { spawnsPerMinute: 30, maxTreeDepth: 6, maxChildrenPerAgent: 20 },
    }),

    'task.tree': (p) => {
      const roots = p.rootId === undefined ? childrenOf(null) : [getTask(p.rootId)];
      const depth = p.depth ?? (p.rootId === undefined ? 0 : 32);
      const out: TaskNode[] = [];
      const walk = (t: Task, d: number) => {
        out.push(node(t));
        if (d < depth) for (const c of childrenOf(t.id)) walk(c, d + 1);
      };
      for (const r of roots) walk(r, 0);
      const ids = new Set(out.map((n) => n.id));
      return {
        nodes: out,
        deps: deps.filter((d) => ids.has(d.blockerId) && ids.has(d.blockedId)),
      };
    },

    'task.get': (p) => {
      const t = getTask(p.id);
      return {
        task: node(t),
        blockers: deps.filter((d) => d.blockedId === t.id).map((d) => d.blockerId),
        blocks: deps.filter((d) => d.blockerId === t.id).map((d) => d.blockedId),
      };
    },

    'task.create': (p) => {
      const parent = p.parentId === undefined ? null : getTask(p.parentId);
      const siblings = childrenOf(parent?.id ?? null);
      const t: Task = {
        id: newId('task') as Task['id'],
        parentId: parent?.id ?? null,
        ord: (siblings.at(-1)?.ord ?? 0) + 1,
        title: p.title,
        brief: p.brief ?? '',
        acceptance: p.acceptance ?? '',
        phase: p.phase ?? parent?.phase ?? 'approved',
        intent: 'todo',
        archivedAt: null,
        model: p.model ?? null,
        effort: p.effort ?? null,
        size: p.size ?? null,
        leaderRunId: null,
        pickedRunId: null,
        repo: null,
        isOption: false,
        noRepo: false,
        version: 1,
        createdAt: ts(),
        updatedAt: ts(),
      };
      tasks.set(t.id, t);
      emit('task.created', t.id, { title: t.title, parentId: t.parentId });
      return { task: t };
    },

    // A stand-in for core's planMarkdown: the same shape (prose, then the task part with facts).
    'plan.get': (p) => {
      const root = getTask(p.id);
      const prose = plans.get(root.id);
      const lines = [`# ${root.title}`];
      if (root.brief !== '') lines.push('', root.brief);
      lines.push('', '## Plan', '', prose?.prose ?? '_No plan prose yet._');
      const kids = childrenOf(root.id);
      if (kids.length > 0) lines.push('', '## Tasks');
      const walk = (t: Task, num: string, depth: number) => {
        const facts = [
          t.size === null ? null : `size ${t.size}`,
          t.model === null ? null : `model ${t.model}`,
          t.phase === 'draft' ? 'draft' : null,
        ].filter((x) => x !== null);
        const after = deps
          .filter((d) => d.blockedId === t.id)
          .map((d) => tasks.get(d.blockerId)?.title ?? d.blockerId);
        if (after.length > 0) facts.push(`after: ${after.join(', ')}`);
        lines.push('', `${'#'.repeat(Math.min(6, depth + 2))} ${num} ${t.title}`);
        if (facts.length > 0) lines.push('', `_${facts.join(' · ')}_`);
        if (t.brief !== '') lines.push('', t.brief);
        if (t.acceptance !== '') lines.push('', '**Done when**', '', t.acceptance);
        childrenOf(t.id).forEach((c, i) => {
          walk(c, `${num}.${String(i + 1)}`, depth + 1);
        });
      };
      kids.forEach((c, i) => {
        walk(c, String(i + 1), 1);
      });
      return { plan: prose ?? null, markdown: `${lines.join('\n')}\n`, sections: [] };
    },

    'comment.list': (p) => {
      const root = p.rootId === undefined ? null : getTask(p.rootId);
      const under =
        root === null ? null : new Set([root.id, ...descendants(root.id).map((t) => t.id)]);
      return {
        threads: threads.filter((t) =>
          under === null ? t.taskId === p.taskId : under.has(t.taskId) || t.rootId === root?.id,
        ),
      };
    },

    'plan.approve': (p) => {
      const root = getTask(p.id);
      if (root.version !== p.expectVersion)
        throw new CaptainError('conflict', `task changed (version ${root.version})`);
      const drafts = [root, ...descendants(root.id)].filter((t) => t.phase === 'draft');
      const problems = drafts
        .filter((t) => childrenOf(t.id).length === 0 && t.acceptance.trim() === '')
        .map((t) => ({
          taskId: t.id,
          problem: 'no_acceptance' as const,
          message: `"${t.title}" has no acceptance criteria`,
        }));
      if (problems.length > 0)
        throw new CaptainError('validation', 'the plan is not ready', undefined, { problems });
      for (const t of drafts) {
        touch(t, { phase: 'approved' });
        emit('task.updated', t.id, { patch: { phase: 'approved' } });
      }
      return { approved: drafts.map((t) => t.id), task: getTask(root.id) };
    },

    'task.update': (p) => {
      const t = getTask(p.id);
      if (t.version !== p.expectVersion) {
        throw new CaptainError('conflict', `task changed (version ${t.version})`, undefined, {
          current: t,
        });
      }
      const next = touch(t, definedOnly(p.patch));
      emit('task.updated', t.id, { patch: p.patch });
      return { task: next };
    },

    'task.log': (p) => {
      const t = getTask(p.id);
      emit('task.logged', t.id, { kind: p.kind, text: p.text });
      return { seq: events.length };
    },

    'task.history': (p) => {
      const t = getTask(p.id);
      const runIds = new Set(runsOf(t.id).map((r) => r.id as string));
      const items = events
        .filter((e) => e.entityId === t.id || runIds.has(e.entityId))
        .map((e) => ({
          seq: e.seq,
          ts: e.ts,
          actor: e.actor,
          type: e.type,
          text: describe(e),
        }));
      const limit = p.limit ?? 100;
      return { items: items.slice(-limit), nextCursor: null };
    },

    'run.start': (p) => ({ run: startRun(getTask(p.taskId), p) }),

    'run.send': (p) => {
      const run = getRun(p.id);
      if (!LIVE.has(run.state)) throw new CaptainError('conflict', `run is ${run.state}`);
      if (run.state === 'working') return { outcome: 'queued' };
      ptyFor(run).deliver(p.text, Math.max(latency * 2, 1));
      return { outcome: 'delivered' };
    },

    'run.log': (p) => {
      const run = getRun(p.id);
      const pty = ptyFor(run);
      // Ended fixture runs never streamed here: give them the output they would have logged.
      const script = run.role === 'verifier' ? headlessScript(run) : bootScript(run);
      const text = pty.logText() === '' ? script.join('') : pty.logText();
      const bytes = new TextEncoder().encode(text);
      const offset = Math.min(p.offset ?? 0, bytes.length);
      const slice = bytes.subarray(offset, offset + (p.limit ?? 256 * 1024));
      let bin = '';
      for (const b of slice) bin += String.fromCharCode(b);
      const next = offset + slice.length;
      return {
        data: btoa(bin),
        offset,
        nextOffset: next,
        size: bytes.length,
        eof: next >= bytes.length,
      };
    },

    // Mock logs are a few KiB: replay re-feeds them whole, as for a real run with no keyframes yet.
    'run.keyframes': (p) => {
      getRun(p.id);
      return { keyframes: [] };
    },
    'run.keyframe': (p) => {
      getRun(p.id);
      return { keyframe: null };
    },

    'run.stop': (p) => {
      const run = getRun(p.id);
      if (!LIVE.has(run.state)) return { run };
      const state: RunState = p.force === true ? 'killed' : 'exited';
      const next = setRunState(run, state, { endedAt: ts(), exitCode: 0, takenOver: false });
      emit('run.ended', run.id, { state, taskId: run.taskId });
      ptyFor(run).end(state, 0);
      return { run: next };
    },

    'run.takeover': (p) => {
      const run = getRun(p.id);
      if (!LIVE.has(run.state)) throw new CaptainError('conflict', `run is ${run.state}`);
      const next: Run = { ...run, takenOver: p.on };
      runs.set(run.id, next);
      emit('run.state_changed', run.id, { takenOver: p.on, taskId: run.taskId });
      return { run: next };
    },

    'run.get': (p) => ({ run: getRun(p.id) }),

    'run.list': (p) => {
      let items = [...runs.values()].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
      if (p.taskId !== undefined) {
        const t = getTask(p.taskId);
        items = items.filter((r) => r.taskId === t.id);
      }
      const states = p.states;
      if (states !== undefined) items = items.filter((r) => states.includes(r.state));
      if (p.live === true) items = items.filter((r) => LIVE.has(r.state));
      return { items: items.slice(0, p.limit ?? 50), nextCursor: null };
    },

    'ask.list': (p) => {
      let items = [...asks.values()].sort((a, b) => b.createdAt.localeCompare(a.createdAt));
      if (p.state !== undefined) items = items.filter((a) => a.state === p.state);
      if (p.routeTo !== undefined) items = items.filter((a) => a.routeTo === p.routeTo);
      if (p.taskId !== undefined) {
        const t = getTask(p.taskId);
        items = items.filter((a) => a.taskId === t.id);
      }
      return { items: items.slice(0, p.limit ?? 50), nextCursor: null };
    },

    'ask.answer': (p) => {
      const a = resolve(asks, p.id, 'ask');
      const next: Ask = {
        ...a,
        state: 'answered',
        answer: p.text,
        answeredAt: ts(),
        closedBy: 'user',
      };
      asks.set(a.id, next);
      emit('ask.answered', a.id, { taskId: a.taskId });
      return { ask: next };
    },

    'ask.decide': (p) => {
      const a = resolve(asks, p.id, 'ask');
      const answer =
        p.decision === 'allow' ? 'allow' : `deny${p.message === undefined ? '' : `: ${p.message}`}`;
      const next: Ask = { ...a, state: 'answered', answer, answeredAt: ts(), closedBy: 'user' };
      asks.set(a.id, next);
      emit('ask.answered', a.id, { taskId: a.taskId });
      return { ask: next };
    },

    'ask.route': (p) => {
      const a = resolve(asks, p.id, 'ask');
      const next: Ask = { ...a, routeTo: p.routeTo };
      asks.set(a.id, next);
      emit('ask.routed', a.id, { taskId: a.taskId });
      return { ask: next };
    },

    'ask.dismiss': (p) => {
      const a = resolve(asks, p.id, 'ask');
      const next: Ask = {
        ...a,
        state: 'dismissed',
        answeredAt: ts(),
        closedBy: 'user',
        closeReason: p.reason ?? null,
      };
      asks.set(a.id, next);
      emit('ask.dismissed', a.id, { taskId: a.taskId });
      return { ask: next };
    },

    'captain.status': () => {
      const run = captainRunId === null ? null : (runs.get(captainRunId) ?? null);
      return {
        run,
        mode: run !== null && LIVE.has(run.state) ? captainMode : 'off',
        pendingTurns: 0,
        lastCheckpointAt: '2026-12-14T10:05:00.000Z',
      };
    },

    'captain.history': (p) => {
      const limit = p.limit ?? 200;
      return { items: captainMessages.slice(-limit), nextCursor: null };
    },

    'captain.send': (p) => {
      const run = captainRun();
      const turnId = newId('captainMessage');
      addCaptain(run, turnId, 'user', 'user_text', p.text);
      // A canned answer a moment later, so the dock shows a whole turn.
      setTimeout(
        () => {
          addCaptain(run, turnId, 'user', 'tool_call', 'Bash: capi task tree --json');
          addCaptain(run, turnId, 'user', 'assistant_text', `Noted: "${p.text}". (mock Captain)`);
        },
        Math.max(latency, 1) * 4,
      );
      return { turnId, runId: run.id, outcome: 'delivered' };
    },

    'captain.raw': () => ({
      runId: captainRunId,
      events: captainMessages.map((m, i) => ({
        line: i,
        data: { type: m.kind === 'user_text' ? 'user' : 'assistant', text: m.body },
      })),
      truncated: false,
    }),

    'captain.terminal': (p) => {
      const run = captainRun();
      captainMode = p.on ? 'terminal' : 'headless';
      const next = { ...run, takenOver: p.on };
      runs.set(run.id, next);
      emit('run.updated', run.id, { takenOver: p.on });
      return { run: next, mode: captainMode };
    },

    'events.tail': (p) => {
      const since = p.since ?? 0;
      const page = events.filter((e) => e.seq > since).slice(0, p.limit ?? 200);
      return { events: page, nextSince: page.at(-1)?.seq ?? since };
    },

    // Sign-in happens in a browser against the daemon; the mock marks it signed in at once.
    'connector.list': () => ({ items: [...connectors.values()] }),

    'connector.add': (p) => {
      if (connectors.has(p.name)) throw new CaptainError('conflict', `connector ${p.name} exists`);
      const c: Connector = {
        name: p.name,
        url: p.url,
        roles: p.roles,
        autoApprove: p.autoApprove ?? [],
        state: 'needs_login',
        expiresAt: null,
        lastError: null,
      };
      connectors.set(p.name, c);
      return { connector: c };
    },

    'connector.login': (p) => {
      const c = getConnector(p.name);
      connectors.set(p.name, { ...c, state: 'connected', expiresAt: ts() });
      return {
        authorizeUrl: `https://auth.example.test/authorize?state=${p.name}`,
        expiresAt: ts(),
      };
    },

    'connector.complete': (p) => {
      const state = /[?&]state=([^&]+)/.exec(p.url)?.[1] ?? '';
      const c = getConnector(state);
      const next: Connector = { ...c, state: 'connected', expiresAt: ts(), lastError: null };
      connectors.set(c.name, next);
      return { connector: next };
    },

    'connector.set': (p) => {
      const cur = getConnector(p.name);
      const c = {
        ...cur,
        roles: p.roles ?? cur.roles,
        autoApprove: p.autoApprove ?? cur.autoApprove,
      };
      connectors.set(p.name, c);
      return { connector: c };
    },

    'connector.remove': (p) => ({ removed: connectors.delete(p.name) }),

    // #107: a small made-up diff per task, so the code panels have something to show.
    'code.diff': (p) => {
      const t = getTask(p.taskId);
      const file = `src/${t.id.slice(-4)}.ts`;
      return {
        taskId: t.id,
        view: 'worktree',
        base: 'HEAD',
        head: 'worktree',
        files: [
          {
            path: file,
            oldPath: null,
            status: 'modified',
            additions: 2,
            deletions: 1,
            binary: false,
            tasks: [],
          },
        ],
        pending: [],
        overlaps: [],
        patch:
          p.path === undefined
            ? null
            : `diff --git a/${file} b/${file}\n@@ -1,2 +1,3 @@\n-old line\n+new line\n+another\n context\n`,
        truncated: false,
        note: null,
      };
    },
    'verdict.list': () => ({ items: [] }),
    'task.commits': () => ({ branch: null, baseSha: null, mergedSha: null, items: [] }),
  };

  function captainRun(): Run {
    const existing = captainRunId === null ? undefined : runs.get(captainRunId);
    if (existing !== undefined) return existing;
    const run: Run = {
      id: newId('run') as Run['id'],
      taskId: null,
      role: 'captain',
      model: 'opus',
      effort: null,
      cwd: '/Users/you/repos/captain-ide',
      sessionRef: null,
      resumedFrom: null,
      state: 'idle',
      confidence: 'certain',
      takenOver: false,
      lastSignal: null,
      lastSignalAt: null,
      tokensIn: 0,
      tokensOut: 0,
      costUsd: 0,
      costIsEstimate: false,
      ctxTokens: null,
      ctxWindow: null,
      ctxPct: null,
      diffStat: null,
      exitCode: null,
      adapter: 'claude-code',
      createdAt: ts(),
      startedAt: ts(),
      endedAt: null,
    };
    runs.set(run.id, run);
    captainRunId = run.id;
    captainMode = 'headless';
    emit('run.created', run.id, {});
    return run;
  }

  function addCaptain(
    run: Run,
    turnId: string,
    origin: CaptainMessage['origin'],
    kind: CaptainMessage['kind'],
    body: string,
  ): void {
    const m: CaptainMessage = {
      id: newId('captainMessage') as CaptainMessage['id'],
      runId: run.id,
      turnId,
      origin,
      kind,
      body,
      ok: kind === 'tool_call' ? true : null,
      createdAt: ts(),
    };
    captainMessages.push(m);
    emit('captain.message_added', m.id, { message: m }, 'system');
  }

  function describe(e: Event): string {
    const text = e.payload['text'];
    const run = e.entityId.slice(-8);
    if (e.type === 'task.created') return 'created';
    if (e.type === 'task.updated') {
      return `changed ${Object.keys(asRecord(e.payload['patch'])).join(', ')}`;
    }
    if (e.type === 'task.logged') {
      // As the daemon words it (core tasks/queries.ts): the kind, then the text.
      const kind = e.payload['kind'];
      const body = typeof text === 'string' ? text : 'note';
      return typeof kind === 'string' ? `${kind}: ${body}` : body;
    }
    if (e.type === 'run.created') return `run ${run} created`;
    if (e.type === 'run.ended') return `run ${run} ended`;
    if (e.type === 'run.state_changed') {
      const to = e.payload['to'];
      if (typeof to === 'string') return `run ${run} → ${to}`;
      return e.payload['takenOver'] === true
        ? 'you took over the terminal'
        : 'terminal handed back';
    }
    return e.type;
  }

  // --- Transport -------------------------------------------------------------------------------

  const delay = () => new Promise<void>((r) => setTimeout(r, latency));

  function dispatch<M extends MethodName>(method: M, raw: ParamsOf<M>): ResultOf<M> {
    const def = METHODS[method];
    const parsed = def.params.safeParse(raw);
    if (!parsed.success) {
      throw new CaptainError('validation', parsed.error.message, undefined, parsed.error.issues);
    }
    const handler = handlers[method] as ((p: unknown) => unknown) | undefined;
    if (handler === undefined) {
      throw new CaptainError('internal', `the mock transport does not implement ${method}`);
    }
    // Results go through the schema too, so a mock that drifts from the protocol fails loudly.
    return def.result.parse(handler(parsed.data)) as ResultOf<M>;
  }

  const transport: MockTransport = {
    calls,

    async call(method, params, opts) {
      calls.push({ method, params, opts });
      await delay();
      if (status.state !== 'connected') {
        throw new CaptainError('daemon_unavailable', 'daemon is not reachable (mock)');
      }
      if (METHODS[method].destructive === true && opts?.confirmed !== true) {
        throw new CaptainError('confirm_required', `${method} needs confirmation`);
      }
      return dispatch(method, params);
    },

    subscribe(topics, onEvent, opts): Subscription {
      const sub = { topics, cb: onEvent };
      subscribers.add(sub);
      const since = opts?.sinceSeq;
      if (since !== undefined) {
        for (const e of events.filter((ev) => ev.seq > since))
          queueMicrotask(() => {
            onEvent(e);
          });
      }
      return { close: () => subscribers.delete(sub) };
    },

    openTerminal(runId: string, size: TerminalSize): Promise<TerminalChannel> {
      const run = getRun(runId);
      return Promise.resolve(ptyFor(run).attach(size, latency));
    },

    confirm(req) {
      return Promise.resolve(options.confirm?.(req) ?? true);
    },

    onStatus(listener) {
      statusListeners.add(listener);
      queueMicrotask(() => {
        listener(status);
      });
      return () => statusListeners.delete(listener);
    },

    setStatus(next) {
      status = next;
      for (const l of statusListeners) l(next);
    },
  };
  return transport;
}

function asRecord(v: unknown): Record<string, unknown> {
  return typeof v === 'object' && v !== null ? (v as Record<string, unknown>) : {};
}

/** A patch with absent keys dropped, so it can be spread over an entity. */
function definedOnly(patch: object): Partial<Task> {
  return Object.fromEntries(Object.entries(patch).filter(([, v]) => v !== undefined));
}
