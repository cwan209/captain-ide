import type { AgentSetup } from '../../agentConfig.ts';
import type { Role } from '@captain/protocol';
import { join } from 'node:path';
import { claudeCodeAdapter, type Adapter } from '@captain/adapters';
import type { Core } from '@captain/core';
import type { TaskId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import type { Clock } from '../../clock.ts';
import type { Logger } from '../../log.ts';
import { withFakeAgent } from './fakeAgent.ts';
import { interruptPreviousRuns, reapOrphans } from './reconciler.ts';
import type { ReaperLimits } from './reaper.ts';
import { RunRepo } from './repo.ts';
import { RunsService, type RecoveryReport } from './service.ts';
import { Supervisor } from './supervisor.ts';
import {
  claudeTrust,
  grantClaudeTrust,
  isCaptainOwned,
  revokeClaudeTrust,
  type TrustState,
} from './trust.ts';

export {
  endedForRestart,
  RESTARTED_AT_TRUST,
  RunsService,
  taskBrief,
  type RecoveryReport,
  type SendOutcome,
  type StartRunRequest,
} from './service.ts';
export { DANGEROUS_BASH, GIT_WRITES } from './policy.ts';
export { DEFAULT_REAPER_LIMITS, type ReaperLimits } from './reaper.ts';
export { replaySpool, SpoolLineSchema, type SpoolLine } from './spool.ts';
export type { Snapshot } from './screen.ts';
export type { ExitInfo, TerminalSink } from './supervisor.ts';

export interface RunsDomainOptions {
  core: Core;
  runsDir: string;
  /** Captain-created worktrees: Claude trust may be written for directories under it. */
  worktreesDir?: string | undefined;
  backupsDir?: string | undefined;
  home: string;
  socketPath: string;
  capPath: string;
  agentPath?: string | undefined;
  /** The agent sandbox (§22.2): on unless CAPTAIN_SANDBOX=0; never for the fake agent. */
  sandbox?: { userHome: string; allowedDomains: readonly string[] } | undefined;
  /** git's common directory for a run's cwd (git domain, injected). */
  gitCommonDir?: (cwd: string) => Promise<string | undefined>;
  /** The git directory of a local-path origin for a run's cwd (git domain, injected). */
  localOriginDir?: (cwd: string) => Promise<string | undefined>;
  hostEnv: Readonly<Record<string, string | undefined>>;
  /** MCP servers and user-settings choice per role, from config.json (agentConfig.ts). */
  agentSetup?: ((role: Role, runToken: string) => AgentSetup) | undefined;
  bus: Bus;
  log: Logger;
  epoch: () => number;
  /** Test mode: run the harness's fake agent instead of claude. */
  fakeAgent?: { entry: string; nodePath: string } | undefined;
  adapters?: ReadonlyMap<string, Adapter>;
  trust?: (dir: string) => Promise<TrustState>;
  /** A task run's working directory: its worktree (issue #58), made by the git domain. */
  taskCwd?: (taskId: TaskId) => Promise<string>;
  /** The task's tree works in no repository (§15.2): its agents get the plain-directory prompt. */
  isPlainTask?: (taskId: TaskId) => boolean;
  /** Every directory the task's tree runs agents in (git domain): trusted before they start. */
  treeDirs?: (taskId: TaskId) => readonly string[];
  graceMs?: number;
  /** Replay keyframe interval per live run (§5.3). */
  keyframeEveryMs?: number;
  probeDelayMs?: number;
  startGateMs?: number;
  approvalWaitMs?: number;
  now?: () => string;
  clock?: Clock;
  reaper?: ReaperLimits;
  resumeGraceMs?: number;
}

export interface ReconcileReport {
  orphanedProcs: number;
  interruptedRuns: number;
  recovery: RecoveryReport;
}

export interface RunsDomain {
  service: RunsService;
  /** Terminal attach for the server's terminal connections. */
  terminal: Pick<Supervisor, 'attach' | 'input' | 'resize' | 'setTakenOver' | 'has'>;
  /** A Captain worktree is gone: drop its Claude trust entry (§8.2). */
  revokeTrust(dir: string): Promise<void>;
  /**
   * Startup step 4 (§7.2): orphans from proc records, then runs the DB still calls live; those are
   * resumed (§7.5) unless the daemon is in safe mode, where each gets an ask instead.
   */
  reconcile(opts: { resume: boolean }): Promise<ReconcileReport>;
  /** Start the Reaper's 60 s rounds (§6.3); the clock's advance also runs one. */
  startReaper(): void;
  stop(reason: 'drain' | 'shutdown'): Promise<void>;
}

export function createRunsDomain(opts: RunsDomainOptions): RunsDomain {
  const now = opts.now ?? opts.clock?.now ?? (() => new Date().toISOString());
  const log = opts.log.child({ domain: 'runs' });
  const repo = new RunRepo(opts.core, opts.bus, now);
  const graceMs = opts.graceMs ?? 5000;
  // Supervisor hooks call into the service, which needs the supervisor: break the cycle late.
  const ref: { service?: RunsService } = {};
  const hostHome = opts.hostEnv['HOME'] ?? '';
  /** Trust for Captain's own worktrees only; false when any dir is not one or the write failed. */
  const grantTrust = async (dirs: readonly string[]): Promise<boolean> => {
    if (hostHome === '' || opts.worktreesDir === undefined) return false;
    const root = opts.worktreesDir;
    const owned = dirs.filter((dir) => isCaptainOwned(dir, root));
    if (owned.length === 0) return false;
    const r = await grantClaudeTrust(owned, {
      home: hostHome,
      backupDir: opts.backupsDir ?? join(opts.home, 'backups'),
      log,
    });
    if (!r.granted) log.warn('workspace trust not written', { dirs: owned, reason: r.reason });
    return r.granted && owned.length === dirs.length;
  };
  const supervisor = new Supervisor({
    runsDir: opts.runsDir,
    log,
    trust: opts.trust ?? ((dir) => claudeTrust(dir, hostHome)),
    grantTrust: (dir) => grantTrust([dir]),
    graceMs,
    ...(opts.keyframeEveryMs === undefined ? {} : { keyframeEveryMs: opts.keyframeEveryMs }),
    hooks: {
      streamLine: (runId, data) => ref.service?.onStreamLine(runId, data),
      screenChanged: (runId) => ref.service?.onScreenChanged(runId),
      exited: (runId, info) => ref.service?.onExited(runId, info),
    },
  });
  let claude: Adapter = claudeCodeAdapter;
  if (opts.fakeAgent !== undefined)
    claude = withFakeAgent(claude, { ...opts.fakeAgent, hostEnv: opts.hostEnv });
  let reaperTimer: NodeJS.Timeout | undefined;
  let offAdvance: (() => void) | null | undefined;
  const service = new RunsService({
    repo,
    epoch: opts.epoch,
    supervisor,
    adapters: opts.adapters ?? new Map([[claude.id, claude]]),
    bus: opts.bus,
    log,
    env: {
      home: opts.home,
      socketPath: opts.socketPath,
      capPath: opts.capPath,
      agentPath: opts.agentPath,
      // The fake agent ignores Claude's settings; a sandbox block there would only mislead.
      sandbox: opts.fakeAgent === undefined ? opts.sandbox : undefined,
      hostEnv: opts.hostEnv,
      ...(opts.agentSetup === undefined ? {} : { agentSetup: opts.agentSetup }),
    },
    now,
    ...(opts.probeDelayMs === undefined ? {} : { probeDelayMs: opts.probeDelayMs }),
    ...(opts.startGateMs === undefined ? {} : { startGateMs: opts.startGateMs }),
    ...(opts.worktreesDir === undefined
      ? {}
      : { ownsDir: (dir: string) => isCaptainOwned(dir, opts.worktreesDir ?? '') }),
    ...(opts.taskCwd === undefined ? {} : { taskCwd: opts.taskCwd }),
    ...(opts.treeDirs === undefined ? {} : { treeDirs: opts.treeDirs, grantTrust }),
    ...(opts.isPlainTask === undefined ? {} : { isPlainTask: opts.isPlainTask }),
    ...(opts.gitCommonDir === undefined ? {} : { gitCommonDir: opts.gitCommonDir }),
    ...(opts.localOriginDir === undefined ? {} : { localOriginDir: opts.localOriginDir }),
    ...(opts.approvalWaitMs === undefined ? {} : { approvalWaitMs: opts.approvalWaitMs }),
    ...(opts.clock === undefined ? {} : { nowMs: opts.clock.nowMs }),
    ...(opts.reaper === undefined ? {} : { reaper: opts.reaper }),
    ...(opts.resumeGraceMs === undefined ? {} : { resumeGraceMs: opts.resumeGraceMs }),
  });
  ref.service = service;
  return {
    service,
    terminal: supervisor,
    revokeTrust: async (dir) => {
      if (hostHome === '' || opts.worktreesDir === undefined) return;
      if (!isCaptainOwned(dir, opts.worktreesDir)) return;
      const r = await revokeClaudeTrust(dir, {
        home: hostHome,
        backupDir: opts.backupsDir ?? join(opts.home, 'backups'),
        log,
      });
      if (!r.granted) log.warn('workspace trust not removed', { dir, reason: r.reason });
    },
    reconcile: async ({ resume }) => {
      const orphans = await reapOrphans(opts.runsDir, log, { graceMs });
      // Captain's run is the Captain domain's to resume (captain/service recover), with its own
      // policy and dock notes; resuming it here too would start a second Captain.
      const interrupted = (await interruptPreviousRuns(repo, log, { graceMs })).filter(
        ({ run }) => run.role !== 'captain',
      );
      let recovery: RecoveryReport = { resumed: [], lossy: [], asked: [] };
      // A run's recorded children that outlived the daemon (a dev server, a background shell) were
      // just killed: its resume is not lossless.
      const killedChildren = new Set(
        orphans.filter((o) => o.killed.some((pid) => pid !== o.rootPid)).map((o) => o.runId),
      );
      if (resume) recovery = await service.recover(interrupted, killedChildren);
      else {
        for (const { run, was } of interrupted) {
          repo.ask({
            body: `Run ${run.id} was ${was} when Captain stopped. Captain is in safe mode after repeated crashes and resumed nothing; restart it with \`capi daemon restart\` once the cause is fixed.`,
            kind: 'interrupted',
            runId: run.id,
            taskId: run.taskId,
          });
          recovery.asked.push(run.id);
        }
      }
      return { orphanedProcs: orphans.length, interruptedRuns: interrupted.length, recovery };
    },
    startReaper: () => {
      reaperTimer ??= setInterval(() => service.reap(), 60_000);
      reaperTimer.unref();
      offAdvance ??= opts.clock?.onAdvance(() => service.reap()) ?? null;
    },
    stop: async () => {
      if (reaperTimer !== undefined) clearInterval(reaperTimer);
      offAdvance?.();
      await supervisor.stopAll();
    },
  };
}
