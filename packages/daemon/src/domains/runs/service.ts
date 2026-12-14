import { randomBytes, randomUUID, timingSafeEqual } from 'node:crypto';
import { join } from 'node:path';
import {
  stripControls,
  type Adapter,
  type LaunchPlan,
  type RawSignal,
  type RunContext,
  type RunPolicy,
  type SendAction,
} from '@captain/adapters';
import {
  CaptainError,
  isLive,
  isTerminal,
  newId,
  type AgentEvent,
  type IdRef,
  type Origin,
  type Role,
  type Run,
  type RunId,
  type TaskId,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { stateAfter } from './reduce.ts';
import type { RunStore } from './store.ts';
import type { ExitInfo, Supervisor } from './supervisor.ts';

export interface StartRunRequest {
  taskId: TaskId | null;
  role: Role;
  brief: string;
  model: string;
  effort?: string;
  cwd: string;
  policy?: RunPolicy;
  adapter?: string;
  /** Continue an earlier run's session in a new run (§7.5). */
  resume?: { from: RunId; note?: string };
}

export type SendOutcome = 'delivered' | 'queued' | 'asked_user';

export interface RunsServiceDeps {
  store: RunStore;
  supervisor: Supervisor;
  adapters: ReadonlyMap<string, Adapter>;
  bus: Bus;
  log: Logger;
  env: {
    home: string;
    socketPath: string;
    capPath: string;
    agentPath?: string | undefined;
    hostEnv: Readonly<Record<string, string | undefined>>;
  };
  now?: () => string;
  /** Debounce for probing the screen of a starting run (trust dialog detection). */
  probeDelayMs?: number;
}

const BRACKETED_PASTE = (text: string) => `\u001b[200~${stripControls(text)}\u001b[201~\r`;

/**
 * Run use cases (§4.6): every entry point (socket, scheduler, subscriptions, recovery) calls these.
 * Process work goes to the Supervisor, translation to the adapter, state to the RunStore.
 */
export class RunsService {
  private readonly plans = new Map<RunId, LaunchPlan>();
  private readonly tokens = new Map<RunId, Buffer>();
  private readonly queued = new Map<RunId, { text: string; msgId: string }[]>();
  private readonly probeTimers = new Map<RunId, NodeJS.Timeout>();
  private readonly d: RunsServiceDeps;
  private readonly now: () => string;

  constructor(deps: RunsServiceDeps) {
    this.d = deps;
    this.now = deps.now ?? (() => new Date().toISOString());
  }

  private adapterFor(run: Run): Adapter {
    const a = this.d.adapters.get(run.adapter);
    if (a === undefined) throw new CaptainError('internal', `no adapter ${run.adapter}`);
    return a;
  }

  private ctx(run: Run): RunContext {
    const plan = this.plans.get(run.id);
    if (plan === undefined) throw new CaptainError('conflict', `run ${run.id} has no process`);
    return { run, plan };
  }

  private save(id: RunId, patch: Partial<Omit<Run, 'id'>>): Run {
    const run = this.d.store.update(id, patch);
    this.d.bus.emit('run.changed', run);
    return run;
  }

  get(ref: IdRef): Run {
    return this.d.store.resolve(ref);
  }

  list(filter?: Parameters<RunStore['list']>[0]): Run[] {
    return this.d.store.list(filter);
  }

  /** Constant-time check of a run credential (§10.4). Only live runs authenticate. */
  verifyToken(runId: RunId, token: string): Run | null {
    const expected = this.tokens.get(runId);
    const run = this.d.store.get(runId);
    if (expected === undefined || run === undefined || isTerminal(run.state)) return null;
    const given = Buffer.from(token);
    return given.length === expected.length && timingSafeEqual(given, expected) ? run : null;
  }

  async startRun(req: StartRunRequest): Promise<Run> {
    const adapterId = req.adapter ?? 'claude-code';
    const adapter = this.d.adapters.get(adapterId);
    if (adapter === undefined) throw new CaptainError('validation', `unknown adapter ${adapterId}`);

    let sessionRef: string = randomUUID();
    if (req.resume !== undefined) {
      const prev = this.d.store.get(req.resume.from);
      if (prev?.sessionRef === null || prev === undefined) {
        throw new CaptainError('not_found', `run ${req.resume.from} has no session to resume`);
      }
      // One process per session: the previous run must be over before its session is reopened.
      if (isLive(prev.state)) throw new CaptainError('conflict', `run ${prev.id} is still live`);
      sessionRef = prev.sessionRef;
    }

    const id = newId('run') as RunId;
    const token = randomBytes(24).toString('base64url');
    const run = this.d.store.create({
      id,
      taskId: req.taskId,
      role: req.role,
      adapter: adapterId,
      model: req.model,
      effort: req.effort ?? null,
      cwd: req.cwd,
      sessionRef,
      resumedFrom: req.resume?.from ?? null,
      state: 'queued',
      confidence: 'certain',
      takenOver: false,
      lastSignal: null,
      lastSignalAt: null,
      tokensIn: 0,
      tokensOut: 0,
      costUsd: null,
      costIsEstimate: true,
      ctxTokens: null,
      ctxWindow: null,
      ctxPct: null,
      diffStat: null,
      exitCode: null,
      createdAt: this.now(),
      startedAt: null,
      endedAt: null,
    });
    this.d.bus.emit('run.changed', run);

    const plan = adapter.plan({
      runId: id,
      role: req.role,
      brief: req.brief,
      model: req.model,
      ...(req.effort === undefined ? {} : { effort: req.effort }),
      cwd: req.cwd,
      ...(req.resume === undefined
        ? {}
        : { resume: req.resume.note === undefined ? {} : { note: req.resume.note } }),
      policy: req.policy ?? {},
      capPath: this.d.env.capPath,
      runDir: this.d.supervisor.runDir(id),
      sessionRef,
      hostEnv: this.d.env.hostEnv,
      captainEnv: {
        CAPTAIN_RUN_ID: id,
        CAPTAIN_RUN_TOKEN: token,
        CAPTAIN_SOCK: this.d.env.socketPath,
        CAPTAIN_HOME: this.d.env.home,
        ...(req.taskId === null ? {} : { CAPTAIN_TASK_ID: req.taskId }),
      },
      ...(this.d.env.agentPath === undefined ? {} : { agentPath: this.d.env.agentPath }),
    });
    this.plans.set(id, plan);
    this.tokens.set(id, Buffer.from(token));

    const result = await this.d.supervisor.start(id, plan);
    if (!result.ok) {
      // Not answered by keystroke and not written to ~/.claude.json: a person decides (spike §8).
      this.d.bus.emit('run.needs_user', {
        runId: id,
        kind: 'workspace_trust',
        detail: `Claude has not been trusted in ${result.path}. Open \`claude\` there once and choose "Yes, I trust this folder", then start the run again.`,
      });
      return this.save(id, { lastSignal: 'blocked:workspace_trust', lastSignalAt: this.now() });
    }
    return this.save(id, { state: 'starting', confidence: 'guessed', startedAt: this.now() });
  }

  /** One native signal (hook, stream line, screen probe) → neutral events → run state. */
  ingest(runId: RunId, raw: RawSignal, at: string = this.now()): readonly AgentEvent[] {
    const run = this.d.store.get(runId);
    if (run === undefined) {
      this.d.log.warn('signal for unknown run dropped', {
        runId,
        source: raw.source,
        name: raw.name,
      });
      return [];
    }
    if (isTerminal(run.state)) return [];
    const plan = this.plans.get(runId);
    if (plan === undefined) return [];
    let events: readonly AgentEvent[];
    try {
      events = this.adapterFor(run).translate(raw, { run, plan });
    } catch (err) {
      this.d.log.error('adapter.translate threw', { runId, name: raw.name, ...errorFields(err) });
      return [];
    }
    let current = run;
    for (const event of events) {
      this.d.bus.emit('run.agent_event', {
        runId,
        ts: at,
        source: raw.source,
        confidence: raw.source === 'screen' ? 'guessed' : 'certain',
        event,
      });
      const patch: Partial<Omit<Run, 'id'>> = {
        lastSignal: event.t === 'blocked' ? `blocked:${event.kind}` : event.t,
        lastSignalAt: at,
      };
      const next = stateAfter(current.state, event);
      if (next !== null) {
        patch.state = next;
        patch.confidence = raw.source === 'screen' ? 'guessed' : 'certain';
      }
      if (event.t === 'usage') {
        if (event.costUsd !== undefined) patch.costUsd = event.costUsd;
        patch.costIsEstimate = event.estimate;
        if (event.ctxTokens !== undefined) patch.ctxTokens = event.ctxTokens;
        if (event.ctxWindow !== undefined) patch.ctxWindow = event.ctxWindow;
        if (event.ctxPct !== undefined) patch.ctxPct = event.ctxPct;
      }
      if (event.t === 'session_started') patch.sessionRef = event.sessionRef;
      current = this.save(runId, patch);
      if (event.t === 'blocked') {
        this.d.bus.emit('run.needs_user', {
          runId,
          kind: 'workspace_trust',
          detail: `Claude is showing its workspace trust dialog in ${plan.cwd}. Captain does not answer it; take over the terminal and choose, or stop the run.`,
        });
      }
      if (event.t === 'session_started') void this.flushQueued(runId);
    }
    return events;
  }

  /** `cap hook <event>` → run.signal. */
  ingestHook(runId: RunId, event: string, payload: unknown, at?: string): void {
    this.ingest(runId, { source: 'hook', name: event, data: payload }, at);
  }

  onStreamLine(runId: RunId, data: unknown): void {
    const type =
      typeof data === 'object' && data !== null ? (data as { type?: unknown }).type : undefined;
    const name = typeof type === 'string' ? type : 'unknown';
    this.ingest(runId, { source: 'stream', name, data });
  }

  /** Probe the screen of runs that have not started a session yet: that is where dialogs appear. */
  onScreenChanged(runId: RunId): void {
    const run = this.d.store.get(runId);
    if (run?.state !== 'starting' || this.probeTimers.has(runId)) return;
    const timer = setTimeout(() => {
      this.probeTimers.delete(runId);
      const probe = this.d.supervisor.probe(runId);
      if (probe !== null) this.ingest(runId, { source: 'screen', name: 'probe', data: probe });
    }, this.d.probeDelayMs ?? 300);
    timer.unref();
    this.probeTimers.set(runId, timer);
  }

  onExited(runId: RunId, info: ExitInfo): void {
    const t = this.probeTimers.get(runId);
    if (t !== undefined) clearTimeout(t);
    this.probeTimers.delete(runId);
    this.queued.delete(runId);
    this.tokens.delete(runId);
    const run = this.d.store.get(runId);
    if (run === undefined || isTerminal(run.state)) return;
    // A long-lived headless run exits 1 after its stdin closes; that is a normal end (spike §3).
    this.save(runId, {
      state: info.stoppedByUs ? 'killed' : 'exited',
      exitCode: info.exitCode,
      endedAt: this.now(),
    });
  }

  async sendToRun(ref: IdRef, text: string, origin: Origin): Promise<SendOutcome> {
    const run = this.get(ref);
    if (!isLive(run.state) && run.state !== 'queued') {
      throw new CaptainError('conflict', `run ${run.id} is ${run.state}`);
    }
    const msgId = randomUUID();
    this.d.log.info('send', { runId: run.id, origin, msgId });
    if (run.state === 'queued' || run.state === 'starting') {
      // No session yet, so no inbox; delivered once SessionStart arrives.
      const q = this.queued.get(run.id) ?? [];
      q.push({ text, msgId });
      this.queued.set(run.id, q);
      return 'queued';
    }
    return this.deliver(run, text, msgId);
  }

  private async deliver(run: Run, text: string, msgId: string): Promise<SendOutcome> {
    const adapter = this.adapterFor(run);
    const ctx = this.ctx(run);
    const atPrompt = (s: Parameters<Adapter['isAtInputPrompt']>[0]) => adapter.isAtInputPrompt(s);
    const primary = adapter.send(ctx, text, msgId);
    const first = await this.d.supervisor.deliver(run.id, primary, atPrompt);
    if (first === 'delivered') return 'delivered';
    if (ctx.plan.kind === 'pty' && primary.via !== 'pty') {
      // Last resort: a bracketed paste, and only at an empty prompt (§6.2).
      const fallback: SendAction = {
        via: 'pty',
        bytes: BRACKETED_PASTE(text),
        requireInputPrompt: true,
      };
      if ((await this.d.supervisor.deliver(run.id, fallback, atPrompt)) === 'delivered')
        return 'delivered';
    }
    this.d.bus.emit('run.needs_user', {
      runId: run.id,
      kind: 'message_not_delivered',
      detail: `A message could not be delivered safely (the agent was not at an empty prompt): ${text.slice(0, 200)}`,
    });
    return 'asked_user';
  }

  private async flushQueued(runId: RunId): Promise<void> {
    const q = this.queued.get(runId);
    if (q === undefined) return;
    this.queued.delete(runId);
    for (const m of q) {
      const run = this.d.store.get(runId);
      if (run === undefined || !isLive(run.state)) return;
      await this.deliver(run, m.text, m.msgId);
    }
  }

  async stopRun(ref: IdRef, opts: { force?: boolean } = {}): Promise<Run> {
    const run = this.get(ref);
    if (run.state === 'queued') return this.save(run.id, { state: 'killed', endedAt: this.now() });
    if (isTerminal(run.state)) return run;
    const adapter = this.adapterFor(run);
    const plan = this.plans.get(run.id);
    await this.d.supervisor.stop(run.id, {
      ...(opts.force === undefined ? {} : { force: opts.force }),
      exitActions: plan === undefined ? [] : adapter.exit({ run, plan }),
      atPrompt: (s) => adapter.isAtInputPrompt(s),
    });
    return this.get(run.id);
  }

  screen(
    ref: IdRef,
    lines = 60,
  ): { text: string; cols: number; rows: number; atInputPrompt: boolean } {
    const run = this.get(ref);
    const shot = this.d.supervisor.text(run.id, lines);
    const probe = this.d.supervisor.probe(run.id);
    if (shot === null || probe === null) {
      throw new CaptainError(
        'conflict',
        `run ${run.id} has no live terminal`,
        'ended runs replay from their log',
      );
    }
    return { ...shot, atInputPrompt: this.adapterFor(run).isAtInputPrompt(probe) };
  }

  runDir(id: RunId): string {
    return this.d.supervisor.runDir(id);
  }

  /** Where `cap hook` spools when the daemon is down (§7.2). */
  static spoolFile(spoolDir: string, runId: string): string {
    return join(spoolDir, `${runId}.jsonl`);
  }
}
