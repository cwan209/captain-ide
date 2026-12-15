import { join } from 'node:path';
import { claudeCodeAdapter, type Adapter } from '@captain/adapters';
import type { Core } from '@captain/core';
import type { TaskId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import type { Logger } from '../../log.ts';
import { withFakeAgent } from './fakeAgent.ts';
import { interruptPreviousRuns, reapOrphans } from './reconciler.ts';
import { RunRepo } from './repo.ts';
import { RunsService } from './service.ts';
import { Supervisor } from './supervisor.ts';
import {
  claudeTrust,
  grantClaudeTrust,
  isCaptainOwned,
  revokeClaudeTrust,
  type TrustState,
} from './trust.ts';

export { RunsService, type SendOutcome, type StartRunRequest } from './service.ts';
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
  hostEnv: Readonly<Record<string, string | undefined>>;
  bus: Bus;
  log: Logger;
  epoch: () => number;
  /** Test mode: run the harness's fake agent instead of claude. */
  fakeAgent?: { entry: string; nodePath: string } | undefined;
  adapters?: ReadonlyMap<string, Adapter>;
  trust?: (dir: string) => Promise<TrustState>;
  /** A task run's working directory: its worktree (issue #58), made by the git domain. */
  taskCwd?: (taskId: TaskId) => Promise<string>;
  graceMs?: number;
  probeDelayMs?: number;
  approvalWaitMs?: number;
  now?: () => string;
}

export interface RunsDomain {
  service: RunsService;
  /** Terminal attach for the server's terminal connections. */
  terminal: Pick<Supervisor, 'attach' | 'input' | 'resize' | 'setTakenOver' | 'has'>;
  /** A Captain worktree is gone: drop its Claude trust entry (§8.2). */
  revokeTrust(dir: string): Promise<void>;
  /** Startup step 4 (§7.2): orphans from proc records, then runs the DB still calls live. */
  reconcile(): Promise<{ orphanedProcs: number; interruptedRuns: number }>;
  stop(reason: 'drain' | 'shutdown'): Promise<void>;
}

export function createRunsDomain(opts: RunsDomainOptions): RunsDomain {
  const now = opts.now ?? (() => new Date().toISOString());
  const log = opts.log.child({ domain: 'runs' });
  const repo = new RunRepo(opts.core, opts.bus, now);
  const graceMs = opts.graceMs ?? 5000;
  // Supervisor hooks call into the service, which needs the supervisor: break the cycle late.
  const ref: { service?: RunsService } = {};
  const hostHome = opts.hostEnv['HOME'] ?? '';
  const supervisor = new Supervisor({
    runsDir: opts.runsDir,
    log,
    trust: opts.trust ?? ((dir) => claudeTrust(dir, hostHome)),
    grantTrust: async (dir) => {
      if (hostHome === '' || opts.worktreesDir === undefined) return false;
      if (!isCaptainOwned(dir, opts.worktreesDir)) return false;
      const r = await grantClaudeTrust(dir, {
        home: hostHome,
        backupDir: opts.backupsDir ?? join(opts.home, 'backups'),
        log,
      });
      if (!r.granted) log.warn('workspace trust not written', { dir, reason: r.reason });
      return r.granted;
    },
    graceMs,
    hooks: {
      streamLine: (runId, data) => ref.service?.onStreamLine(runId, data),
      screenChanged: (runId) => ref.service?.onScreenChanged(runId),
      exited: (runId, info) => ref.service?.onExited(runId, info),
    },
  });
  let claude: Adapter = claudeCodeAdapter;
  if (opts.fakeAgent !== undefined)
    claude = withFakeAgent(claude, { ...opts.fakeAgent, hostEnv: opts.hostEnv });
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
      hostEnv: opts.hostEnv,
    },
    now,
    ...(opts.probeDelayMs === undefined ? {} : { probeDelayMs: opts.probeDelayMs }),
    ...(opts.taskCwd === undefined ? {} : { taskCwd: opts.taskCwd }),
    ...(opts.approvalWaitMs === undefined ? {} : { approvalWaitMs: opts.approvalWaitMs }),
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
    reconcile: async () => {
      const orphans = await reapOrphans(opts.runsDir, log, { graceMs });
      const interruptedRuns = await interruptPreviousRuns(repo, log, { graceMs });
      return { orphanedProcs: orphans.length, interruptedRuns };
    },
    stop: async () => {
      await supervisor.stopAll();
    },
  };
}
