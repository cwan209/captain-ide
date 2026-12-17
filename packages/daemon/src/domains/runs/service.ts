import type { AgentSetup } from '../../agentConfig.ts';
import { randomBytes, randomUUID } from 'node:crypto';
import { readFile, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import {
  type Adapter,
  type LaunchPlan,
  type RawSignal,
  type RunContext,
  type RunPolicy,
  type SandboxSpec,
} from '@captain/adapters';
import {
  ANSWER_IN_TERMINAL,
  decidableInCaptain,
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
  type RunPurpose,
  type Run,
  type RunId,
  type RunState,
  type Task,
  type TaskId,
} from '@captain/protocol';
import type { RunRecord } from '@captain/core';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { bytesOf, orphanRunDirs, purge } from './cleanup.ts';
import { DEFAULT_REAPER_LIMITS, stuckRuns, type ReaperLimits } from './reaper.ts';
import { withRoleRules } from './policy.ts';
import { stateAfter } from './reduce.ts';
import type { RunRepo } from './repo.ts';
import type { ExitInfo, Supervisor } from './supervisor.ts';

/** Starts of one request at a trust dialog before the person is asked instead (#173). */
const MAX_TRUST_STARTS = 3;

/**
 * The last signal of a run the daemon stopped at Claude's trust dialog and started again as a new
 * run (`resumedFrom` → this one). Its end is not news: the request carries on in the new run.
 */
/** A start that replaces a run stopped at the trust dialog, with the messages it never got. */
interface Restart {
  tries: number;
  of: RunId;
  carry?: readonly { text: string; msgId: string; origin: Origin }[];
}

export const RESTARTED_AT_TRUST = 'restarted:workspace_trust';

/** Did this run end only because the daemon started its work again in a new run? */
export function endedForRestart(run: Pick<Run, 'state' | 'lastSignal'>): boolean {
  return isTerminal(run.state) && run.lastSignal === RESTARTED_AT_TRUST;
}

/** Default pause after an agent's SessionStart before the next one spawns (see startGate). */
const DEFAULT_START_SETTLE_MS = 1000;

export interface StartRunRequest {
  taskId: TaskId | null;
  role: Role;
  /** What the run is for, when its role does not say (a plan check runs as a verifier). */
  purpose?: RunPurpose;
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
    /** The agent sandbox (§22.2); undefined only with CAPTAIN_SANDBOX=0 or the fake agent. */
    sandbox?: { userHome: string; allowedDomains: readonly string[] } | undefined;
    agentPath?: string | undefined;
    hostEnv: Readonly<Record<string, string | undefined>>;
    /** Per role; the run token lets the connector proxy recognise the run (connectors domain). */
    agentSetup?: (role: Role, runToken: string) => AgentSetup;
  };
  now?: () => string;
  /** Debounce for probing the screen of a starting run (trust dialog detection). */
  probeDelayMs?: number;
  /** Longest wait for the previous agent to finish starting before the next spawns (#149). */
  startGateMs?: number;
  /** Pause after the previous agent's SessionStart before the next spawns (see startGate). */
  startSettleMs?: number;
  /**
   * Every directory the task's tree runs agents in, and the trust writer for them (runs index):
   * the whole tree is trusted before an agent of it starts (§8.2).
   */
  treeDirs?: (taskId: TaskId) => readonly string[];
  grantTrust?: (dirs: readonly string[]) => Promise<boolean>;
  /** git.worktrees.ensure, injected: runs may not import another domain (§4.4). */
  taskCwd?: (taskId: TaskId) => Promise<string>;
  /** The task's tree works in no repository (§15.2): its agents get the plain-directory prompt. */
  isPlainTask?: (taskId: TaskId) => boolean;
  /** git's common directory for a cwd, injected like taskCwd; the sandbox lets the agent write it. */
  gitCommonDir?: (cwd: string) => Promise<string | undefined>;
  /** The git directory of a local-path origin for a cwd (git domain, injected); workers push to it. */
  localOriginDir?: (cwd: string) => Promise<string | undefined>;
  /**
   * How long a permission hook waits for the person's decision in Captain before the agent falls
   * back to its own terminal dialog (§8.2).
   */
  approvalWaitMs?: number;
  /** Daemon clock in ms; the test clock moves it (system.clockAdvance). */
  nowMs?: () => number;
  reaper?: ReaperLimits;
  /**
   * Captain may trust this directory itself (one of its worktrees): a run stuck at Claude's trust
   * dialog there is restarted instead of asking the person (#173).
   */
  ownsDir?: (dir: string) => boolean;
  /** A resumed run that exits sooner than this failed to resume (§7.5). */
  resumeGraceMs?: number;
}

/** What one interrupted run looked like when its daemon died (§7.3). */
export interface InterruptedRun {
  run: RunRecord;
  was: RunState;
}

export interface RecoveryReport {
  resumed: RunId[];
  /** Resumed, but the session may have lost a step: an `interrupted` ask was left (§7.5). */
  lossy: RunId[];
  /** Not resumed (no session, adapter cannot, or the start failed): an ask was left. */
  asked: RunId[];
}

/** First message of a resumed session (§7.5). The agent reads it, so it is plain English. */
const RESUME_NOTE_LOSSLESS =
  'Captain restarted and your session was resumed. Nothing was lost; continue with your task.';
const RESUME_NOTE_LOSSY =
  'Your process was interrupted (Captain restarted) while you were in the middle of a step. The last tool call may not have completed: check the state of your working directory before you continue.';

const RESUME_NOTE_BACKGROUND =
  'Captain restarted and your session was resumed, but the background tasks and processes you had running were killed. Check which of them you still need and start them again.';

/** Where the last turn's end is recorded in a run directory (read after a crash). */
const TURN_FILE = 'turn.json';

/** A task's brief as a run's first message: title, brief, acceptance (also used by run.start). */
export function taskBrief(task: Pick<Task, 'title' | 'brief' | 'acceptance'>): string {
  return [task.title, task.brief, task.acceptance === '' ? '' : `Done when:\n${task.acceptance}`]
    .filter((s) => s !== '')
    .join('\n\n');
}

/** Events after which an agent is past any permission dialog it showed. */
const MOVED_ON: ReadonlySet<AgentEvent['t']> = new Set([
  'tool_call',
  // A new prompt: the dialog is gone (answered No, which Claude treats as an interrupt).
  'turn_started',
  'user_input',
  'turn_ended',
  'interrupted',
  'session_ended',
  'error',
]);

/** Only for a service built without config (tests); config.ts holds the real default. */
const DEFAULT_APPROVAL_WAIT_MS = 5 * 60_000;

/** How a message-not-delivered ask begins: how the run's end finds it again. */
const NOT_DELIVERED = 'A message could not be delivered safely';

/**
 * Run use cases (§4.6): every entry point (socket, scheduler, subscriptions, recovery) calls these.
 * Process work goes to the Supervisor, translation to the adapter, state to the RunStore.
 */
export class RunsService {
  private readonly plans = new Map<RunId, LaunchPlan>();
  /** Runs the daemon stops because their work is finished: they end `exited`, not `killed`. */
  private readonly finishing = new Set<RunId>();
  private readonly queued = new Map<RunId, { text: string; msgId: string; origin: Origin }[]>();
  private readonly probeTimers = new Map<RunId, NodeJS.Timeout>();
  /** Permission asks whose hook is still open, waiting for the person's decision. */
  private readonly awaiting = new Set<string>();
  /** Runs taken over while a terminal-only permission ask was open: handed back once it closes. */
  private readonly forDialog = new Set<RunId>();
  /** Last pty output per run (clock ms); the DB column is only refreshed every 5 s (§6.2). */
  private readonly lastOutput = new Map<RunId, { at: number; flushed: number }>();
  /** Runs started by recovery, until their resume has held for resumeGraceMs (§7.5). */
  private readonly resuming = new Map<RunId, { deadline: number; brief: string }>();
  /** Exits that arrived before the row left `queued` (a process that dies at once). */
  private readonly earlyExits = new Map<RunId, ExitInfo>();
  /**
   * Agents start one at a time (#149). A claude that is starting writes back the ~/.claude.json
   * it read at its start; a trust entry written for the next run's worktree in that window was
   * wiped, and that run sat at the trust dialog (Mac mini, two runs 0.4 s apart). The next spawn
   * (and its trust write) waits until the previous agent's session has started and startSettleMs
   * more have passed, it has exited, or startGateMs has passed. The settle is there because the
   * write-back can come after SessionStart: on 12/17 the leader's SessionStart hook arrived at
   * 48.064, the worker's trust was written at 48.087, and the leader's stale copy replaced it.
   */
  private startGate: Promise<void> = Promise.resolve();
  /**
   * Runs being stopped because they sat at the trust dialog in a Captain worktree, with how many
   * starts their request has had: the gate above covers a claude that is starting, but any running
   * claude (an exiting verifier, Captain) can still write back a stale ~/.claude.json and drop the
   * next run's trust entry (Mac mini 12/17, 2 of 2 runs with 3 workers at once). A fresh start
   * rewrites the entry before it spawns.
   */
  private readonly trustRetries = new Map<RunId, { req: StartRunRequest; tries: number }>();
  private readonly requests = new Map<RunId, { req: StartRunRequest; tries: number }>();
  private readonly starting = new Map<RunId, () => void>();
  private readonly d: RunsServiceDeps;
  private readonly now: () => string;
  private readonly nowMs: () => number;

  constructor(deps: RunsServiceDeps) {
    this.d = deps;
    this.now = deps.now ?? (() => new Date().toISOString());
    this.nowMs = deps.nowMs ?? (() => Date.parse(this.now()));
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

  /** Run directories with no run row (§5.9 step 4). */
  orphanRunDirs(): Promise<string[]> {
    return orphanRunDirs(this.d.supervisor.runsDir, (id) => this.d.repo.exists(id));
  }

  /** Remove one orphaned run directory, after checking again that it still is one. */
  async removeOrphanRunDir(path: string): Promise<boolean> {
    if (!(await this.orphanRunDirs()).includes(path)) return false;
    await rm(path, { recursive: true, force: true });
    return true;
  }

  /** `capi run takeover`: the person's keystrokes reach the pty only while this is on (§7.3). */
  /** Would a run in `dir` stop at Claude's trust dialog? Lets a caller check before it acts. */
  trustBlocked(dir: string): Promise<boolean> {
    return this.d.supervisor.trustBlocked(dir);
  }

  takeover(ref: IdRef, on: boolean, actor: Actor): Run {
    const run = this.d.repo.get(ref);
    if (on && !this.d.supervisor.has(run.id)) {
      throw new CaptainError('validation', `run ${run.id} has no live terminal to take over`);
    }
    const updated = this.d.repo.update({ id: run.id, takenOver: on }, actor);
    this.d.supervisor.setTakenOver(run.id, on);
    // Taken over to answer a dialog only the terminal can answer: hand it back once that is done,
    // or the run stays "taken over" and Captain's messages wait (web, Mac mini 12/17).
    if (on && this.terminalAsks(run.id).length > 0) this.forDialog.add(run.id);
    else this.forDialog.delete(run.id);
    return this.d.repo.get(updated.id);
  }

  private terminalAsks(runId: RunId): Ask[] {
    return this.d.repo
      .openPermissionsOfRun(runId)
      .map((p) => p.ask)
      .filter((a) => !decidableInCaptain(a));
  }

  private handBackAfterDialog(runId: RunId): void {
    if (!this.forDialog.has(runId) || this.terminalAsks(runId).length > 0) return;
    this.forDialog.delete(runId);
    const run = this.d.repo.get(runId);
    if (!run.takenOver || isTerminal(run.state)) return;
    this.d.repo.update({ id: runId, takenOver: false }, 'system');
    this.d.supervisor.setTakenOver(runId, false);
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

  private async sandboxFor(cwd: string, role: Role): Promise<SandboxSpec | undefined> {
    const sb = this.d.env.sandbox;
    if (sb === undefined) return undefined;
    const gitCommonDir = await this.d.gitCommonDir?.(cwd);
    // Only workers push and fetch (Luke 12/17: a worker fixing a conflict could not fetch over ssh).
    const agentSock = role === 'worker' ? this.d.env.hostEnv['SSH_AUTH_SOCK'] : undefined;
    const pushDir = role === 'worker' ? await this.d.localOriginDir?.(cwd) : undefined;
    return {
      ...(pushDir === undefined ? {} : { pushDirs: [pushDir] }),
      ...(agentSock === undefined || agentSock === '' ? {} : { sshAgentSocket: agentSock }),
      captainHome: this.d.env.home,
      socketPath: this.d.env.socketPath,
      userHome: sb.userHome,
      allowedDomains: sb.allowedDomains,
      ...(gitCommonDir === undefined ? {} : { gitCommonDir }),
    };
  }

  /**
   * `restart`: this start repeats one that stopped at the trust dialog (#173): which start of the
   * request it is, and the run it replaces, recorded as the new run's resumedFrom so the leader,
   * subscription and UI chains that follow resumedFrom follow it too (its session is a new one).
   */
  async startRun(
    req: StartRunRequest,
    actor: Actor = 'system',
    restart: Restart | null = null,
  ): Promise<Run> {
    const tries = restart?.tries ?? 1;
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

    const sandbox = await this.sandboxFor(cwd, req.role);
    const token = randomBytes(24).toString('base64url');
    const newRunId = RunIdSchema.parse(newId('run'));
    const rec = this.d.repo.create(
      {
        id: newRunId,
        taskId: req.taskId,
        role: req.role,
        purpose: req.purpose ?? null,
        adapter: adapterId,
        model: req.model,
        effort: req.effort ?? null,
        cwd,
        sessionRef,
        resumedFrom: req.resume?.from ?? restart?.of ?? null,
        runToken: token,
        // In the run's own directory, so deleting the task can remove the directory (§5.9).
        logPath: join(this.d.supervisor.runDir(newRunId), 'output.log'),
      },
      actor,
    );
    const id = rec.id;
    // Messages the run that hit the trust dialog never got wait in this run's queue from birth, so
    // its SessionStart delivers them. Sent after startRun returned, they raced its first turn and
    // were lost when the agent was already busy with its brief (Mac mini, full suite, #173).
    if (restart?.carry !== undefined && restart.carry.length > 0) {
      this.queued.set(id, [...restart.carry]);
    }

    const plan = adapter.plan({
      runId: id,
      role: req.role,
      brief: req.brief,
      model: req.model,
      ...(req.effort === undefined ? {} : { effort: req.effort }),
      cwd,
      ...(req.taskId !== null && this.d.isPlainTask?.(req.taskId) === true
        ? { place: 'plain' as const }
        : {}),
      ...(req.resume === undefined
        ? {}
        : { resume: req.resume.note === undefined ? {} : { note: req.resume.note } }),
      ...(req.interactive === true ? { interactive: true } : {}),
      policy: {
        ...withRoleRules(req.role, req.policy),
        ...this.d.env.agentSetup?.(req.role, token),
      },
      capPath: this.d.env.capPath,
      ...(sandbox === undefined ? {} : { sandbox }),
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
    if (req.resume === undefined) this.requests.set(id, { req, tries });

    let result: Awaited<ReturnType<RunsServiceDeps['supervisor']['start']>>;
    const before = this.startGate;
    let release: () => void = () => undefined;
    this.startGate = new Promise<void>((r) => {
      release = r;
    });
    const timer = setTimeout(release, this.d.startGateMs ?? 15_000);
    timer.unref();
    this.starting.set(id, () => {
      clearTimeout(timer);
      this.starting.delete(id);
      release();
    });
    await before;
    if (req.taskId !== null) await this.trustTree(req.taskId, plan);
    try {
      result = await this.d.supervisor.start(id, plan);
    } catch (err) {
      this.started(id);
      // No process was ever created. queued → killed is the only way out of `queued` (§6.1);
      // without it the row would sit in `queued` for good and every restart would "interrupt" it.
      this.d.repo.transition(id, 'killed', 'certain', 'spawn_failed');
      this.plans.delete(id);
      throw err;
    }
    if (!result.ok) {
      this.started(id);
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
    const early = this.earlyExits.get(id);
    if (early !== undefined) {
      this.earlyExits.delete(id);
      this.onExited(id, early);
      return this.d.repo.get(id);
    }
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
   * the adapter can't take decisions. Then only the agent's own dialog can answer, the ask says so
   * (ANSWER_IN_TERMINAL) and stays open until the run moves on.
   *
   * `gone` fires when the hook's connection closes. Claude kills the hook when the person answers
   * No in its dialog (Mac mini, 12/15), and nothing else says so: the ask closes then.
   */
  async awaitApproval(
    runId: RunId,
    requestId: string,
    gone?: AbortSignal,
  ): Promise<string | undefined> {
    const run = this.d.repo.get(runId);
    const adapter = this.adapterFor(run);
    if (adapter.capabilities.approvals !== 'decide' || adapter.approvalReply === undefined) {
      return undefined;
    }
    // Whoever took over answers in the terminal; holding the hook would only delay Claude's dialog.
    if (run.takenOver) return undefined;
    const ask = this.d.repo.openPermission(runId, requestId);
    if (ask === null) return undefined;
    this.awaiting.add(ask.id);
    try {
      const decided = await new Promise<Ask | null | 'timeout'>((resolve) => {
        const finish = (a: Ask | null | 'timeout') => {
          clearTimeout(timer);
          off();
          gone?.removeEventListener('abort', onGone);
          resolve(a);
        };
        const onGone = () => {
          finish(null);
          if (this.d.repo.getAsk(ask.id).state === 'open') {
            this.d.repo.dismissAsk(ask.id, 'the agent stopped waiting (answered in its terminal)');
          }
        };
        const off = this.d.bus.on('core.events', (events) => {
          if (!events.some((e) => e.entity === 'ask' && e.entityId === ask.id)) return;
          const now = this.d.repo.getAsk(ask.id);
          if (now.state !== 'open') finish(now);
        });
        const timer = setTimeout(() => {
          finish('timeout');
        }, this.d.approvalWaitMs ?? DEFAULT_APPROVAL_WAIT_MS);
        if (gone?.aborted === true) onGone();
        else gone?.addEventListener('abort', onGone, { once: true });
      });
      if (decided === 'timeout') {
        this.toTerminal(runId, ask, requestId, 'Captain stopped waiting for a decision.');
        return undefined;
      }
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

  /**
   * No hook can carry a decision on this ask any more, but the agent's dialog still waits. Allow or
   * deny on its card would only fail with "no longer waiting" (Mac mini 12/17), so it is filed
   * again for the same request, saying where to answer; it closes like any permission ask once the
   * run moves on. Keystrokes into the dialog are not an option: they answer whichever dialog is on
   * screen, which need not be this request's.
   */
  private toTerminal(runId: RunId, ask: Ask, requestId: string, why: string): void {
    if (this.d.repo.getAsk(ask.id).state !== 'open') return;
    const run = this.d.repo.get(runId);
    if (isTerminal(run.state)) return;
    this.d.repo.dismissAsk(ask.id, `${why} Filed again to be answered in the terminal.`);
    this.d.repo.ask({
      body: `${ask.body}\n\n${why} ${ANSWER_IN_TERMINAL}`,
      kind: 'permission',
      runId,
      taskId: run.taskId,
      requestId,
    });
  }

  /** Permission asks the agent no longer waits on: it was answered in the terminal, or gave up. */
  private closeStalePermissions(runId: RunId, reason: string, event?: AgentEvent): void {
    // Claude shows its own dialog while the hook waits (Mac mini, 12/15), so a waited-on ask can
    // be answered there too: the call running, or the turn ending, says so. Another tool call
    // finishing says nothing about this one, so a waited-on ask stays for that.
    const answered = new Set(event?.t === 'tool_call' ? (event.answers ?? []) : []);
    for (const { ask, requestId } of this.d.repo.openPermissionsOfRun(runId)) {
      const waited = this.awaiting.has(ask.id);
      const ranIt = requestId !== null && answered.has(requestId);
      if (!waited || event?.t !== 'tool_call' || ranIt) this.d.repo.dismissAsk(ask.id, reason);
    }
    this.handBackAfterDialog(runId);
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
      if (event.t === 'turn_ended') this.noteTurnEnd(runId, event.backgroundWork, at);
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
      if (event.t === 'session_started') this.started(runId, true);
      if (event.t === 'session_started' && event.sessionRef !== run.sessionRef) {
        this.d.repo.update({ id: runId, sessionRef: event.sessionRef });
      }
      if (event.t === 'needs_approval') {
        // Taken over: awaitApproval returns at once, so no hook will carry a decision.
        const decides = this.adapterFor(run).capabilities.approvals === 'decide' && !run.takenOver;
        this.needsUser(
          run,
          'permission',
          decides ? event.detail : `${event.detail}\n\n${ANSWER_IN_TERMINAL}`,
          event.requestId,
        );
      }
      if (MOVED_ON.has(event.t))
        this.closeStalePermissions(runId, 'answered in the terminal', event);
      if (event.t === 'blocked' && event.kind === 'network') {
        // No hook can answer Claude's network prompt, so the ask says where to (Mac mini 12/17:
        // the worker said "the user is asked" and nothing reached Needs you). It closes as stale
        // once the agent moves on.
        const host = event.detail ?? 'a host outside the allowed list';
        this.needsUser(
          run,
          'permission',
          `A sandboxed command needs network access to ${host}, and Captain cannot approve this from here. In the terminal, ctrl+x o allows it for this session (ctrl+x y: always); or tell the agent to do without it. ${ANSWER_IN_TERMINAL}`,
        );
      } else if (event.t === 'blocked') {
        void this.atTrustDialog(run, plan.cwd);
      }
      run = this.d.repo.get(runId);
      if (event.t === 'session_started' && run.state === 'starting' && plan.idleAtStart === true) {
        // Launched without a first message (a resumed Captain, headless or in a terminal): no
        // turn starts, so nothing else would move it out of starting before the reaper does.
        this.d.repo.transition(runId, 'idle', 'certain', 'session_started:no_input');
        run = this.d.repo.get(runId);
      }
      // A run launched with a brief starts working on it at once; typed into its terminal then, a
      // queued message found no prompt and was lost (Mac mini, full suite, #173). Wait for the
      // first turn to end instead.
      if (event.t === 'session_started' || (run.state === 'idle' && this.queued.has(runId))) {
        void this.flushQueued(runId);
      }
    }
    return events;
  }

  /**
   * Claude shows its trust dialog. In a Captain worktree whose entry was dropped (a definite
   * "untrusted", which the next start rewrites) the run is stopped and onExited starts it again;
   * anywhere else, or after MAX_TRUST_STARTS, the person is asked.
   */
  private async atTrustDialog(run: Run, cwd: string): Promise<void> {
    if (this.trustRetries.has(run.id)) return;
    const start = this.requests.get(run.id);
    const retry =
      start !== undefined &&
      start.tries < MAX_TRUST_STARTS &&
      this.d.ownsDir?.(cwd) === true &&
      (await this.d.supervisor.trustState(cwd).catch(() => 'unknown')) === 'untrusted';
    if (!retry || this.trustRetries.has(run.id)) {
      if (!retry) {
        this.needsUser(
          run,
          'workspace_trust',
          `Claude is showing its workspace trust dialog in ${cwd}. Captain does not answer it; take over the terminal and choose, or stop the run.`,
        );
      }
      return;
    }
    this.trustRetries.set(run.id, start);
    this.d.log.warn('run stopped at the trust dialog of its worktree; starting it again', {
      runId: run.id,
      cwd,
    });
    void this.d.supervisor.stop(run.id, { force: true }).catch((err: unknown) => {
      this.d.log.warn('could not stop a run at the trust dialog', {
        runId: run.id,
        ...errorFields(err),
      });
    });
  }

  /**
   * The new start of a run stopped at the trust dialog. It carries on what the stopped run was
   * given: messages queued for its session, and (a leader) the asks routed to it.
   */
  private async restartAfterTrust(
    run: Run,
    start: { req: StartRunRequest; tries: number },
    queued: readonly { text: string; msgId: string; origin: Origin }[],
  ): Promise<void> {
    let fresh: Run;
    try {
      fresh = await this.startRun(start.req, 'system', {
        tries: start.tries + 1,
        of: run.id,
        carry: queued,
      });
    } catch (err) {
      if (run.role === 'leader') this.d.repo.rerouteFromLeader(run.id);
      const lost =
        queued.length === 0 ? '' : ` ${queued.length} message(s) sent to it were not delivered.`;
      this.d.repo.ask({
        body: `Run ${run.id} stopped at Claude's trust dialog, and starting it again failed: ${err instanceof Error ? err.message : String(err)}. Start it again.${lost}`,
        kind: 'stuck',
        runId: run.id,
        taskId: run.taskId,
      });
      return;
    }
    this.d.log.info('run started again after the trust dialog', { from: run.id, to: fresh.id });
    if (run.role === 'leader') this.d.repo.rerouteLeader(run.id, fresh.id);
  }

  /**
   * The run's agent is done starting (or never will): the next spawn may go. After a SessionStart
   * (`settle`) only once startSettleMs have passed, since claude may still write its config then.
   */
  private started(runId: RunId, settle = false): void {
    const release = this.starting.get(runId);
    if (release === undefined) return;
    const ms = settle ? (this.d.startSettleMs ?? DEFAULT_START_SETTLE_MS) : 0;
    if (ms <= 0) {
      release();
      return;
    }
    setTimeout(release, ms).unref();
  }

  /**
   * Trust every directory of the task's tree in one write, inside the start gate and right before
   * the spawn (§8.2). The tree's first agent (its leader) thus starts with all its workers' entries
   * already in ~/.claude.json, so the copy it reads and writes back holds them: no later per-worker
   * write has to win a race with a claude that is starting or running. Paths are deterministic
   * (`<worktreesDir>/<task id>`), so worktrees not made yet are trusted too. Later starts find
   * nothing missing and write nothing, unless a claude has since dropped an entry.
   */
  private async trustTree(taskId: TaskId, plan: LaunchPlan): Promise<void> {
    const { treeDirs, grantTrust } = this.d;
    if (treeDirs === undefined || grantTrust === undefined) return;
    // Only a claude in a terminal shows the dialog, and only its plan has the (trust) precondition.
    if (plan.preconditions.length === 0) return;
    try {
      const dirs = treeDirs(taskId);
      const states = await Promise.all(dirs.map((d) => this.d.supervisor.trustState(d)));
      // As the precondition: only a definite "untrusted" is written; "unknown" is left alone.
      const missing = dirs.filter((_, i) => states[i] === 'untrusted');
      if (missing.length > 0) await grantTrust(missing);
    } catch (err) {
      // The start's own precondition still writes the run's own entry.
      this.d.log.warn('tree trust not written', { taskId, ...errorFields(err) });
    }
  }

  /** `capi run heartbeat`: liveness for the reaper, no state change. */
  heartbeat(runId: RunId, note?: string): void {
    this.d.repo.touch(runId, {
      signal: note === undefined ? 'heartbeat' : `heartbeat:${note.slice(0, 80)}`,
    });
  }

  /** `capi hook <event>` → run.signal. */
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
    this.noteOutput(runId);
    if (this.probeTimers.has(runId)) return;
    const run = this.d.repo.get(runId);
    if (run.state !== 'starting') return;
    const timer = setTimeout(() => {
      // Output from here on schedules its own probe.
      this.probeTimers.delete(runId);
      // Parsed first: output that arrived just before this fired is not on the screen yet, and if
      // it was a dialog nothing would come after it to probe again (#179).
      void this.d.supervisor
        .probeParsed(runId)
        .then((probe) => {
          if (probe !== null) this.ingest(runId, { source: 'screen', name: 'probe', data: probe });
        })
        .catch((err: unknown) => {
          this.d.log.warn('screen probe failed', { runId, ...errorFields(err) });
        });
    }, this.d.probeDelayMs ?? 300);
    timer.unref();
    this.probeTimers.set(runId, timer);
  }

  private noteOutput(runId: RunId): void {
    const at = this.nowMs();
    const prev = this.lastOutput.get(runId);
    if (prev !== undefined && at - prev.flushed < 5000) {
      prev.at = at;
      return;
    }
    this.lastOutput.set(runId, { at, flushed: at });
    try {
      this.d.repo.touch(runId, { outputAt: new Date(at).toISOString() });
    } catch {
      /* the row may not exist yet (output before create returns) */
    }
  }

  /**
   * Whether the last turn ended with background work still running (§6.1: Stop with
   * background_tasks is "turn over", not "work done"). Kept in the run directory, not in memory,
   * because the reader is the next daemon, after a crash.
   */
  private noteTurnEnd(runId: RunId, backgroundWork: boolean, at: string): void {
    const file = join(this.d.supervisor.runDir(runId), TURN_FILE);
    // tmp + rename: a crash mid-write must not leave half a file the next daemon can't read.
    const tmp = `${file}.tmp`;
    writeFile(tmp, JSON.stringify({ backgroundWork, at }))
      .then(() => rename(tmp, file))
      .catch((err: unknown) => {
        this.d.log.warn('turn state not recorded', { runId, ...errorFields(err) });
      });
  }

  private async hadBackgroundWork(runId: RunId): Promise<boolean> {
    try {
      const raw: unknown = JSON.parse(
        await readFile(join(this.d.supervisor.runDir(runId), TURN_FILE), 'utf8'),
      );
      return (
        typeof raw === 'object' &&
        raw !== null &&
        (raw as Record<string, unknown>)['backgroundWork'] === true
      );
    } catch {
      return false;
    }
  }

  /**
   * One Reaper round (§6.3): `working` silent for 15 min, or `starting` for 60 s → `stuck`
   * (guessed) and a `stuck` ask. A later hook signal moves the run on again.
   */
  reap(): RunId[] {
    const limits = this.d.reaper ?? DEFAULT_REAPER_LIMITS;
    const stuck = stuckRuns(
      this.d.repo.active(),
      this.nowMs(),
      limits,
      (id) => this.lastOutput.get(id as RunId)?.at,
    );
    const out: RunId[] = [];
    for (const r of stuck) {
      if (this.d.repo.transition(r.id, 'stuck', 'guessed', 'reaper:silent') === null) continue;
      const mins = Math.round(
        (r.state === 'starting' ? limits.startingMs : limits.silentMs) / 60_000,
      );
      this.d.repo.ask({
        body:
          r.state === 'starting'
            ? `Run ${r.id} has not started its session after ${Math.max(1, mins)} min; its terminal may show a dialog. Take over the terminal to look, or stop it.`
            : `Run ${r.id} has shown no activity (no hook signal, no terminal output) for ${mins} min. Look at its terminal, send it a message, or stop it.`,
        kind: 'stuck',
        runId: r.id,
        taskId: r.taskId,
      });
      this.d.log.warn('run looks stuck', { runId: r.id, was: r.state });
      out.push(r.id);
    }
    return out;
  }

  /**
   * Resume what a daemon crash interrupted (§7.5): every run whose adapter can resume gets a new
   * run on the same session (`resumed_from` → the old one). Lossless only if it was idle; any
   * other state resumes with a warning and an `interrupted` ask. Archived tasks stay down.
   */
  async recover(
    items: readonly InterruptedRun[],
    /** Runs whose recorded child processes outlived the daemon and were killed (§7.3 step 3). */
    killedChildren: ReadonlySet<string> = new Set(),
  ): Promise<RecoveryReport> {
    const report: RecoveryReport = { resumed: [], lossy: [], asked: [] };
    for (const { run, was } of items) {
      const ask = (body: string) => {
        this.d.repo.ask({ body, kind: 'interrupted', runId: run.id, taskId: run.taskId });
        // Not resumed: what waited on this leader goes to the person.
        if (run.role === 'leader') this.d.repo.rerouteFromLeader(run.id);
      };
      // The process that asked is gone, so nobody can act on an answer; a resumed run asks again
      // if it still needs to (Mac mini 12/16: these stayed open and `ask decide` said conflict).
      this.closeStalePermissions(run.id, 'its run was interrupted by a Captain restart');
      const task = run.taskId === null ? null : this.d.repo.task(run.taskId);
      if (task !== null && task.archivedAt !== null) continue;
      const adapter = this.d.adapters.get(run.adapter);
      if (run.sessionRef === null || adapter?.capabilities.resume !== true) {
        ask(`Run ${run.id} was ${was} when Captain stopped and cannot be resumed. Start it again.`);
        report.asked.push(run.id);
        continue;
      }
      // Idle is lossless only if nothing ran on in the background (Mac mini, 12/15: a Stop with
      // background_tasks was resumed as lossless and the background shell was silently gone).
      const background = (await this.hadBackgroundWork(run.id)) || killedChildren.has(run.id);
      const lossless = was === 'idle' && !background;
      const brief = task === null ? '' : taskBrief(task);
      try {
        const next = await this.startRun(
          {
            taskId: run.taskId,
            role: run.role,
            ...purposeOf(run),
            brief,
            model: run.model,
            ...(run.effort === null ? {} : { effort: run.effort }),
            resume: {
              from: run.id,
              note: lossless
                ? RESUME_NOTE_LOSSLESS
                : was === 'idle'
                  ? RESUME_NOTE_BACKGROUND
                  : RESUME_NOTE_LOSSY,
            },
          },
          'system',
        );
        if (next.state === 'exited') {
          // Gone before startRun even returned: the session could not be opened.
          await this.resumeFailed(next, brief);
        } else {
          this.resuming.set(next.id, {
            deadline: this.nowMs() + (this.d.resumeGraceMs ?? 30_000),
            brief,
          });
        }
        report.resumed.push(next.id);
        if (run.role === 'leader') this.d.repo.rerouteLeader(run.id, next.id);
        if (!lossless) {
          ask(
            was === 'idle'
              ? `Run ${run.id} was idle with background work running when Captain stopped. Its session was resumed as ${next.id}; the background processes are gone.`
              : `Run ${run.id} was ${was} when Captain stopped. Its session was resumed as ${next.id}, but the step in progress may not have finished.`,
          );
          report.lossy.push(next.id);
        }
        this.d.log.info('run resumed after daemon restart', { from: run.id, to: next.id, was });
      } catch (err) {
        ask(`Run ${run.id} was ${was} when Captain stopped; resuming it failed. Start it again.`);
        report.asked.push(run.id);
        this.d.log.error('resume failed', { runId: run.id, ...errorFields(err) });
      }
    }
    return report;
  }

  /** The session could not be resumed (gone, corrupt): start fresh from the brief, and say so. */
  private async resumeFailed(run: Run, brief: string): Promise<void> {
    this.d.log.warn('resumed run exited at once; starting a fresh session', { runId: run.id });
    try {
      const fresh = await this.startRun(
        {
          taskId: run.taskId,
          role: run.role,
          ...purposeOf(run),
          brief,
          model: run.model,
          ...(run.effort === null ? {} : { effort: run.effort }),
          cwd: run.cwd,
        },
        'system',
      );
      this.d.repo.ask({
        body: `Run ${run.id} could not resume its session, so ${fresh.id} started a fresh one from the task brief. Earlier conversation is not in its context.`,
        kind: 'interrupted',
        runId: fresh.id,
        taskId: run.taskId,
      });
    } catch (err) {
      this.d.repo.ask({
        body: `Run ${run.id} could not resume its session, and a fresh start failed too. Start it again.`,
        kind: 'interrupted',
        runId: run.id,
        taskId: run.taskId,
      });
      this.d.log.error('fresh start after failed resume failed', errorFields(err));
    }
  }

  onExited(runId: RunId, info: ExitInfo): void {
    // Died before startRun recorded the spawn: queued → exited is not a legal step, so wait for it.
    if (this.plans.has(runId) && this.d.repo.get(runId).state === 'queued') {
      this.earlyExits.set(runId, info);
      return;
    }
    this.started(runId);
    const resuming = this.resuming.get(runId);
    this.resuming.delete(runId);
    this.lastOutput.delete(runId);
    const t = this.probeTimers.get(runId);
    if (t !== undefined) clearTimeout(t);
    this.probeTimers.delete(runId);
    const queued = this.queued.get(runId) ?? [];
    this.queued.delete(runId);
    this.plans.delete(runId);
    this.requests.delete(runId);
    const retry = this.trustRetries.get(runId);
    this.trustRetries.delete(runId);
    this.closeStalePermissions(runId, 'the run ended');
    // "This run is stuck" (a trust dialog, a silent agent) means nothing once it has ended; left
    // open it would sit in Needs you for good (#149).
    for (const ask of this.d.repo.openStuckOfRun(runId))
      this.d.repo.dismissAsk(ask.id, 'the run ended');
    // Nor does a message it could not be given: there is no one left to give it to (a leader
    // wrote to a worker that was finishing; the ask stayed in Needs you for good, 12/17).
    for (const ask of this.d.repo.openOfRun(runId)) {
      if (ask.kind === 'question' && ask.body.startsWith(NOT_DELIVERED)) {
        this.d.repo.dismissAsk(ask.id, 'the run ended');
      }
    }
    // A leader started again keeps its asks: restartAfterTrust moves them to the new run.
    if (retry === undefined) this.d.repo.rerouteFromLeader(runId);
    // A long-lived headless run exits 1 after its stdin closes; that is a normal end (spike §3).
    const finished = this.finishing.delete(runId);
    this.d.repo.transition(
      runId,
      info.stoppedByUs && !finished ? 'killed' : 'exited',
      'certain',
      // The reason stays on the run row and in run.ended (12/17: "killed (exit 143)" with no why).
      retry === undefined ? 'process:exit' : RESTARTED_AT_TRUST,
      info.exitCode,
    );
    if (resuming !== undefined && !info.stoppedByUs && this.nowMs() < resuming.deadline) {
      void this.resumeFailed(this.d.repo.get(runId), resuming.brief);
    }
    if (retry !== undefined) {
      void this.restartAfterTrust(this.d.repo.get(runId), retry, queued);
    }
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
      q.push({ text, msgId, origin });
      this.queued.set(run.id, q);
      return 'queued';
    }
    return this.deliver(run, text, msgId, origin);
  }

  /**
   * Only the person's own messages may reach the agent as the person (#132): the adapter types them
   * into the terminal. Everything else goes where the agent sees it as relayed, and never falls
   * back to typing, which would let Captain or another agent speak as the person.
   */
  private async deliver(
    run: Run,
    text: string,
    msgId: string,
    origin: Origin,
  ): Promise<SendOutcome> {
    const adapter = this.adapterFor(run);
    const ctx = this.ctx(run);
    const atPrompt = (s: Parameters<Adapter['isAtInputPrompt']>[0]) => adapter.isAtInputPrompt(s);
    const from = origin === 'user' ? 'user' : 'relay';
    for (const action of adapter.send(ctx, text, msgId, from)) {
      if ((await this.d.supervisor.deliver(run.id, action, atPrompt)) === 'delivered') {
        this.d.log.info('delivered', { runId: run.id, msgId, via: action.via });
        return 'delivered';
      }
    }
    this.needsUser(
      run,
      'message_not_delivered',
      `${NOT_DELIVERED} (the agent was not at an empty prompt): ${text.slice(0, 200)}`,
    );
    return 'asked_user';
  }

  private async flushQueued(runId: RunId): Promise<void> {
    const q = this.queued.get(runId);
    if (q === undefined) return;
    const now = this.d.repo.get(runId);
    // Only the person's messages are typed, so only they need the empty prompt of an idle run.
    const typed = this.plans.get(runId)?.kind !== 'headless' && q.some((m) => m.origin === 'user');
    if (typed && now.state === 'starting') return;
    this.queued.delete(runId);
    for (const m of q) {
      const run = this.d.repo.get(runId);
      if (!isLive(run.state)) return;
      await this.deliver(run, m.text, m.msgId, m.origin);
    }
  }

  /**
   * `finished`: the daemon ends a run whose work is done (a verifier that recorded its verdict, the
   * worker of a done task, the leader of a finished tree), so it reads as a normal end.
   */
  async stopRun(ref: IdRef, opts: { force?: boolean; finished?: boolean } = {}): Promise<Run> {
    const run = this.get(ref);
    if (run.state === 'queued') {
      this.d.repo.transition(run.id, 'killed', 'certain', 'user:stop');
      return this.get(run.id);
    }
    if (isTerminal(run.state)) return run;
    if (opts.finished === true) this.finishing.add(run.id);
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

  /** Where `capi hook` spools when the daemon is down (§7.2). */
  static spoolFile(spoolDir: string, runId: string): string {
    return join(spoolDir, `${runId}.jsonl`);
  }
}

/** A run started again in its place does the same job (a resumed plan check is still one). */
function purposeOf(run: Run): { purpose?: RunPurpose } {
  return run.purpose === undefined || run.purpose === null ? {} : { purpose: run.purpose };
}
