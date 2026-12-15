import { randomBytes, randomUUID } from 'node:crypto';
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
  RunIdSchema,
  type Actor,
  type AgentEvent,
  type Ask,
  type IdRef,
  type Origin,
  type ParsedParamsOf,
  type ResultOf,
  type Role,
  type Run,
  type RunId,
  type TaskId,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { bytesOf, purge } from './cleanup.ts';
import { stateAfter } from './reduce.ts';
import type { RunRepo } from './repo.ts';
import type { ExitInfo, Supervisor } from './supervisor.ts';

export interface StartRunRequest {
  taskId: TaskId | null;
  role: Role;
  brief: string;
  model: string;
  effort?: string;
  /** Default: the task's worktree (taskCwd); required for runs without a task (Captain). */
  cwd?: string;
  policy?: RunPolicy;
  adapter?: string;
  /** Continue an earlier run's session in a new run (§7.5). */
  resume?: { from: RunId; note?: string };
  /** A pty even for a headless role (Captain opened in a terminal, §11). */
  interactive?: boolean;
}

export type SendOutcome = 'delivered' | 'queued' | 'asked_user';

export interface RunsServiceDeps {
  repo: RunRepo;
  /** This daemon start's epoch (§5.3), recorded on every process it spawns. */
  epoch: () => number;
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
  /** git.worktrees.ensure, injected: runs may not import another domain (§4.4). */
  taskCwd?: (taskId: TaskId) => Promise<string>;
  /**
   * How long a permission hook waits for the person's decision in Captain before the agent falls
   * back to its own terminal dialog (§8.2).
   */
  approvalWaitMs?: number;
}

/** Events after which an agent is past any permission dialog it showed. */
const MOVED_ON: ReadonlySet<AgentEvent['t']> = new Set([
  'tool_call',
  'turn_ended',
  'interrupted',
  'session_ended',
  'error',
]);

const DEFAULT_APPROVAL_WAIT_MS = 5 * 60_000;

const BRACKETED_PASTE = (text: string) => `\u001b[200~${stripControls(text)}\u001b[201~\r`;

/**
 * Run use cases (§4.6): every entry point (socket, scheduler, subscriptions, recovery) calls these.
 * Process work goes to the Supervisor, translation to the adapter, state to the RunStore.
 */
export class RunsService {
  private readonly plans = new Map<RunId, LaunchPlan>();
  private readonly queued = new Map<RunId, { text: string; msgId: string }[]>();
  private readonly probeTimers = new Map<RunId, NodeJS.Timeout>();
  /** Permission asks whose hook is still open, waiting for the person's decision. */
  private readonly awaiting = new Set<string>();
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

  get(ref: IdRef): Run {
    return this.d.repo.get(ref);
  }

  /** Bytes task.delete would free for these run logs (their run directories). */
  logBytes(logPaths: readonly string[]): Promise<number> {
    return bytesOf(logPaths, this.d.supervisor.runsDir);
  }

  /**
   * Remove the files of every cleanup job still pending, or of one job (§5.9 step 3). Runs after
   * task.delete commits and again at startup, so a crash in between only delays the removal.
   */
  async runCleanups(onlyJob?: string): Promise<void> {
    for (const job of this.d.repo.pendingCleanups()) {
      if (onlyJob !== undefined && job.id !== onlyJob) continue;
      const results = await purge(job, this.d.supervisor.runsDir);
      if (results.length === 0) continue;
      const after = this.d.repo.reportCleanup(job.id, results);
      if (after.state === 'needs_attention') {
        this.d.log.warn('cleanup job needs attention', {
          job: job.id,
          errors: after.items.filter((i) => i.error !== undefined).map((i) => i.target),
        });
      }
    }
  }

  /** `cap run takeover`: the person's keystrokes reach the pty only while this is on (§7.3). */
  takeover(ref: IdRef, on: boolean, actor: Actor): Run {
    const run = this.d.repo.get(ref);
    if (on && !this.d.supervisor.has(run.id)) {
      throw new CaptainError('validation', `run ${run.id} has no live terminal to take over`);
    }
    const updated = this.d.repo.update({ id: run.id, takenOver: on }, actor);
    this.d.supervisor.setTakenOver(run.id, on);
    return this.d.repo.get(updated.id);
  }

  list(p: ParsedParamsOf<'run.list'>): ResultOf<'run.list'> {
    return this.d.repo.list(p);
  }

  liveCount(): number {
    return this.d.repo.active().filter((r) => isLive(r.state)).length;
  }

  /** A run credential (§10.4): the token must belong to this run, and the run must be live. */
  verifyToken(runId: RunId, token: string): Run | null {
    const rec = this.d.repo.byToken(token);
    return rec?.id === runId ? this.d.repo.get(runId) : null;
  }

  async startRun(req: StartRunRequest, actor: Actor = 'system'): Promise<Run> {
    const adapterId = req.adapter ?? 'claude-code';
    const adapter = this.d.adapters.get(adapterId);
    if (adapter === undefined) throw new CaptainError('validation', `unknown adapter ${adapterId}`);

    let sessionRef: string = randomUUID();
    let cwd = req.cwd;
    if (req.resume !== undefined) {
      const prev = this.d.repo.get(req.resume.from);
      if (prev.sessionRef === null) {
        throw new CaptainError('not_found', `run ${prev.id} has no session to resume`);
      }
      // One process per session: the previous run must be over before its session is reopened.
      if (isLive(prev.state)) throw new CaptainError('conflict', `run ${prev.id} is still live`);
      sessionRef = prev.sessionRef;
      // Claude keeps sessions per project directory: a resume only finds it from the same cwd.
      cwd ??= prev.cwd;
    }
    // §4.6 order is create → worktree → plan; the worktree comes first here so a failed `git
    // worktree add` leaves no run row behind that could never start.
    if (cwd === undefined && req.taskId !== null && this.d.taskCwd !== undefined) {
      cwd = await this.d.taskCwd(req.taskId);
    }
    if (cwd === undefined) throw new CaptainError('validation', 'a run without a task needs a cwd');

    const token = randomBytes(24).toString('base64url');
    const newRunId = RunIdSchema.parse(newId('run'));
    const rec = this.d.repo.create(
      {
        id: newRunId,
        taskId: req.taskId,
        role: req.role,
        adapter: adapterId,
        model: req.model,
        effort: req.effort ?? null,
        cwd,
        sessionRef,
        resumedFrom: req.resume?.from ?? null,
        runToken: token,
        // In the run's own directory, so deleting the task can remove the directory (§5.9).
        logPath: join(this.d.supervisor.runDir(newRunId), 'output.log'),
      },
      actor,
    );
    const id = rec.id;

    const plan = adapter.plan({
      runId: id,
      role: req.role,
      brief: req.brief,
      model: req.model,
      ...(req.effort === undefined ? {} : { effort: req.effort }),
      cwd,
      ...(req.resume === undefined
        ? {}
        : { resume: req.resume.note === undefined ? {} : { note: req.resume.note } }),
      ...(req.interactive === true ? { interactive: true } : {}),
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
        // The contract test records hook payloads from real Claude; the env allowlist drops it.
        ...(this.d.env.hostEnv['CAPTAIN_RECORD_FIXTURES'] === '1'
          ? { CAPTAIN_RECORD_FIXTURES: '1' }
          : {}),
      },
      ...(this.d.env.agentPath === undefined ? {} : { agentPath: this.d.env.agentPath }),
    });
    this.plans.set(id, plan);

    let result: Awaited<ReturnType<typeof this.d.supervisor.start>>;
    try {
      result = await this.d.supervisor.start(id, plan);
    } catch (err) {
      // No process was ever created. queued → killed is the only way out of `queued` (§6.1);
      // without it the row would sit in `queued` for good and every restart would "interrupt" it.
      this.d.repo.transition(id, 'killed', 'certain', 'spawn_failed');
      this.plans.delete(id);
      throw err;
    }
    if (!result.ok) {
      // Never answered by keystroke. Trust is written only for Captain's own worktrees (Luke, 12/14);
      // any other directory is the person's call (spike §8).
      this.d.repo.touch(id, { signal: 'blocked:workspace_trust' });
      this.needsUser(
        rec,
        'workspace_trust',
        `Claude has not been trusted in ${result.path}. Open \`claude\` there once and choose "Yes, I trust this folder", then start the run again.`,
      );
      return this.d.repo.get(id);
    }
    this.d.repo.started({
      id,
      pid: result.pid,
      // pty and detached children lead their own session and group.
      pgid: result.pid,
      sid: result.pid,
      pidStart: result.pidStart,
      daemonEpoch: this.d.epoch(),
      sessionRef,
    });
    // Output that arrived while the row was still `queued` was not probed; look once now.
    this.onScreenChanged(id);
    // stdin of a stream-json session takes messages at once; no need to wait for SessionStart.
    if (plan.kind === 'headless') void this.flushQueued(id);
    return this.d.repo.get(id);
  }

  private needsUser(
    run: Pick<Run, 'id' | 'taskId'>,
    kind: 'workspace_trust' | 'message_not_delivered' | 'permission',
    detail: string,
    requestId?: string,
  ): void {
    if (kind !== 'permission') this.d.bus.emit('run.needs_user', { runId: run.id, kind, detail });
    this.d.repo.ask({
      body: detail,
      kind:
        kind === 'permission' ? 'permission' : kind === 'workspace_trust' ? 'stuck' : 'question',
      runId: run.id,
      taskId: run.taskId,
      ...(requestId === undefined ? {} : { requestId }),
    });
  }

  /** Whether a permission ask can still be decided in Captain (its hook is open). */
  isAwaitingApproval(askId: string): boolean {
    return this.awaiting.has(askId);
  }

  /**
   * Hold a permission hook open until the person decides in Captain (§8.2). Returns the text the
   * hook prints for the agent, or undefined: no decision in time, the person is at the terminal, or
   * the adapter can't take decisions. Then the agent shows its own dialog and the ask stays open
   * until the run moves on.
   */
  async awaitApproval(runId: RunId, requestId: string): Promise<string | undefined> {
    const run = this.d.repo.get(runId);
    const adapter = this.adapterFor(run);
    if (adapter.capabilities.approvals !== 'decide' || adapter.approvalReply === undefined) {
      return undefined;
    }
    // Someone typing in the terminal sees the dialog; don't hide it behind a wait.
    if (run.takenOver) return undefined;
    const ask = this.d.repo.openPermission(runId, requestId);
    if (ask === null) return undefined;
    this.awaiting.add(ask.id);
    try {
      const decided = await new Promise<Ask | null>((resolve) => {
        const finish = (a: Ask | null) => {
          clearTimeout(timer);
          off();
          resolve(a);
        };
        const off = this.d.bus.on('core.events', (events) => {
          if (!events.some((e) => e.entity === 'ask' && e.entityId === ask.id)) return;
          const now = this.d.repo.getAsk(ask.id);
          if (now.state !== 'open') finish(now);
        });
        const timer = setTimeout(() => {
          finish(null);
        }, this.d.approvalWaitMs ?? DEFAULT_APPROVAL_WAIT_MS);
      });
      if (decided?.state !== 'answered' || decided.answer === null) return undefined;
      const message = /^deny: (.*)$/s.exec(decided.answer)?.[1];
      return adapter.approvalReply({
        allow: decided.answer === 'allow',
        ...(message === undefined ? {} : { message }),
      });
    } finally {
      this.awaiting.delete(ask.id);
    }
  }

  /** Permission asks the agent no longer waits on: it was answered in the terminal, or gave up. */
  private closeStalePermissions(runId: RunId, reason: string): void {
    for (const ask of this.d.repo.openPermissionsOfRun(runId)) {
      if (!this.awaiting.has(ask.id)) this.d.repo.dismissAsk(ask.id, reason);
    }
  }

  /** One native signal (hook, stream line, screen probe) → neutral events → run state. */
  ingest(runId: RunId, raw: RawSignal, at: string = this.now()): readonly AgentEvent[] {
    let run: Run;
    try {
      run = this.d.repo.get(runId);
    } catch {
      this.d.log.warn('signal for unknown run dropped', {
        runId,
        source: raw.source,
        name: raw.name,
      });
      return [];
    }
    if (isTerminal(run.state)) return [];
    const plan = this.plans.get(runId);
    // No plan: the process belongs to an earlier daemon (e.g. a spooled hook), already interrupted.
    if (plan === undefined) return [];
    let events: readonly AgentEvent[];
    try {
      events = this.adapterFor(run).translate(raw, { run, plan });
    } catch (err) {
      this.d.log.error('adapter.translate threw', { runId, name: raw.name, ...errorFields(err) });
      return [];
    }
    const confidence = raw.source === 'screen' ? 'guessed' : 'certain';
    for (const event of events) {
      this.d.bus.emit('run.agent_event', { runId, ts: at, source: raw.source, confidence, event });
      const signal = event.t === 'blocked' ? `blocked:${event.kind}` : `${raw.source}:${raw.name}`;
      const next = stateAfter(run.state, event);
      if (next === null || this.d.repo.transition(runId, next, confidence, signal) === null) {
        this.d.repo.touch(runId, { signal });
      }
      if (event.t === 'usage') {
        this.d.repo.usage({
          id: runId,
          costIsEstimate: event.estimate,
          ...(event.costUsd === undefined ? {} : { costUsd: event.costUsd }),
          ...(event.ctxTokens === undefined ? {} : { ctxTokens: event.ctxTokens }),
          ...(event.ctxWindow === undefined ? {} : { ctxWindow: event.ctxWindow }),
          ...(event.ctxPct === undefined ? {} : { ctxPct: event.ctxPct }),
        });
      }
      if (event.t === 'session_started' && event.sessionRef !== run.sessionRef) {
        this.d.repo.update({ id: runId, sessionRef: event.sessionRef });
      }
      if (event.t === 'needs_approval') {
        const decides = this.adapterFor(run).capabilities.approvals === 'decide';
        this.needsUser(
          run,
          'permission',
          decides
            ? `${event.tool}: ${event.detail}`
            : `${event.tool}: ${event.detail}. Answer it in the run's terminal.`,
          event.requestId,
        );
      }
      if (MOVED_ON.has(event.t)) this.closeStalePermissions(runId, 'answered in the terminal');
      if (event.t === 'blocked') {
        this.needsUser(
          run,
          'workspace_trust',
          `Claude is showing its workspace trust dialog in ${plan.cwd}. Captain does not answer it; take over the terminal and choose, or stop the run.`,
        );
      }
      run = this.d.repo.get(runId);
      if (
        event.t === 'session_started' &&
        run.state === 'starting' &&
        plan.kind === 'headless' &&
        (plan.stdinLines ?? []).length === 0
      ) {
        // Launched without a first message (a resumed Captain): nothing will move it to working.
        this.d.repo.transition(runId, 'idle', 'certain', 'session_started:no_input');
        run = this.d.repo.get(runId);
      }
      if (event.t === 'session_started') void this.flushQueued(runId);
    }
    return events;
  }

  /** `cap run heartbeat`: liveness for the reaper, no state change. */
  heartbeat(runId: RunId, note?: string): void {
    this.d.repo.touch(runId, {
      signal: note === undefined ? 'heartbeat' : `heartbeat:${note.slice(0, 80)}`,
    });
  }

  /** `cap hook <event>` → run.signal. */
  ingestHook(runId: RunId, event: string, payload: unknown, at?: string): readonly AgentEvent[] {
    return this.ingest(runId, { source: 'hook', name: event, data: payload }, at);
  }

  onStreamLine(runId: RunId, data: unknown): void {
    const type =
      typeof data === 'object' && data !== null ? (data as { type?: unknown }).type : undefined;
    const name = typeof type === 'string' ? type : 'unknown';
    this.ingest(runId, { source: 'stream', name, data });
  }

  /** Probe the screen of runs that have not started a session yet: that is where dialogs appear. */
  onScreenChanged(runId: RunId): void {
    if (this.probeTimers.has(runId)) return;
    const run = this.d.repo.get(runId);
    if (run.state !== 'starting') return;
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
    this.plans.delete(runId);
    this.closeStalePermissions(runId, 'the run ended');
    this.d.repo.rerouteFromLeader(runId);
    // A long-lived headless run exits 1 after its stdin closes; that is a normal end (spike §3).
    this.d.repo.transition(
      runId,
      info.stoppedByUs ? 'killed' : 'exited',
      'certain',
      'process:exit',
      info.exitCode,
    );
  }

  async sendToRun(ref: IdRef, text: string, origin: Origin): Promise<SendOutcome> {
    const run = this.get(ref);
    if (!isLive(run.state) && run.state !== 'queued') {
      throw new CaptainError('conflict', `run ${run.id} is ${run.state}`);
    }
    const msgId = randomUUID();
    this.d.log.info('send', { runId: run.id, origin, msgId });
    const headlessStarting =
      run.state === 'starting' && this.plans.get(run.id)?.kind === 'headless';
    if ((run.state === 'queued' || run.state === 'starting') && !headlessStarting) {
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
    this.needsUser(
      run,
      'message_not_delivered',
      `A message could not be delivered safely (the agent was not at an empty prompt): ${text.slice(0, 200)}`,
    );
    return 'asked_user';
  }

  private async flushQueued(runId: RunId): Promise<void> {
    const q = this.queued.get(runId);
    if (q === undefined) return;
    this.queued.delete(runId);
    for (const m of q) {
      const run = this.d.repo.get(runId);
      if (!isLive(run.state)) return;
      await this.deliver(run, m.text, m.msgId);
    }
  }

  async stopRun(ref: IdRef, opts: { force?: boolean } = {}): Promise<Run> {
    const run = this.get(ref);
    if (run.state === 'queued') {
      this.d.repo.transition(run.id, 'killed', 'certain', 'user:stop');
      return this.get(run.id);
    }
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

  /** Where a run's raw output is (`run.log`, replay). */
  logPathOf(ref: IdRef): string {
    return this.d.repo.record(ref).logPath;
  }

  runDir(id: RunId): string {
    return this.d.supervisor.runDir(id);
  }

  /** Where `cap hook` spools when the daemon is down (§7.2). */
  static spoolFile(spoolDir: string, runId: string): string {
    return join(spoolDir, `${runId}.jsonl`);
  }
}
