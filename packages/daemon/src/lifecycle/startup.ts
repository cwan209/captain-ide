import { mkdir, unlink } from 'node:fs/promises';
import { join } from 'node:path';
import { createCore, openDb, type Core } from '@captain/core';
import { CaptainError, type DaemonPhase } from '@captain/protocol';
import { Bus } from '../bus.ts';
import type { DaemonConfig } from '../config.ts';
import { createGitDomain, type GitDomain } from '../domains/git/index.ts';
import {
  createRunsDomain,
  replaySpool,
  type RunsDomain,
  type RunsDomainOptions,
} from '../domains/runs/index.ts';
import { AsksService } from '../domains/asks/service.ts';
import {
  brokenSourceAsk,
  createSourcesDomain,
  seedGithubWatch,
  type SourcesDomain,
} from '../domains/sources/index.ts';
import { SubscriptionsService } from '../domains/subscriptions/index.ts';
import { errorFields, type Logger } from '../log.ts';
import { createDispatcher } from '../server/dispatch.ts';
import { createHandlers } from '../server/handlers.ts';
import { loadOrCreateUserKey } from '../server/identity.ts';
import { createSocketServer, restrictSocket } from '../server/socketServer.ts';
import { acquireSocket, stillOwner } from './singleInstance.ts';

export interface Daemon {
  readonly phase: DaemonPhase;
  readonly epoch: number;
  readonly runs: RunsDomain;
  readonly git: GitDomain;
  readonly core: Core;
  readonly bus: Bus;
  /** Resolves with the exit code the process should use. */
  readonly done: Promise<number>;
  shutdown(reason: string, code?: number): Promise<number>;
}

export type StartOutcome =
  { started: true; daemon: Daemon } | { started: false; reason: 'another_daemon' };

export interface StartOptions {
  log: Logger;
  hostEnv: Readonly<Record<string, string | undefined>>;
  /** Overrides for tests (adapters, trust checks, timings). */
  runs?: Partial<Omit<RunsDomainOptions, 'core' | 'bus' | 'log' | 'epoch'>>;
  ownerCheckMs?: number;
}

/** Filled in once the DB is open; until then only system.status answers (with phase `starting`). */
interface Live {
  core: Core;
  runs: RunsDomain;
  git: GitDomain;
  sources: SourcesDomain;
  subscriptions: SubscriptionsService;
}

/**
 * Startup order (§7.2): single instance (the socket) → open DB and migrate → epoch → serve status
 * and hooks only → replay spooled hooks → reconcile → serve everything.
 */
export async function startDaemon(config: DaemonConfig, opts: StartOptions): Promise<StartOutcome> {
  const log = opts.log;
  for (const dir of [config.home, config.runsDir, config.spoolDir, config.logsDir]) {
    await mkdir(dir, { recursive: true, mode: 0o700 });
  }
  const userKey = await loadOrCreateUserKey(config.userKeyPath);
  const bus = new Bus();
  let phase: DaemonPhase = 'starting';
  let epoch = 0;
  let live: Live | null = null;
  const need = (): Live => {
    if (live === null)
      throw new CaptainError('daemon_unavailable', 'daemon is starting', 'retry in a few seconds');
    return live;
  };
  const startedAt = new Date().toISOString();

  const dispatcher = createDispatcher(
    createHandlers({
      core: () => need().core,
      runs: () => need().runs.service,
      worktrees: () => need().git.worktrees,
      sources: () => need().sources.service,
      subscriptions: () => need().subscriptions,
      cleanup: (jobId) => runCleanups(need(), jobId),
      bus,
      log,
      defaultModel: config.defaultModel,
      status: () => ({
        buildHash: config.buildHash,
        daemonEpoch: epoch,
        phase,
        pid: process.pid,
        startedAt,
        liveRuns: live === null ? 0 : live.runs.service.liveCount(),
      }),
    }),
    () => phase,
    log,
    {
      task: (ref) => need().core.query.tasks.get({ id: ref }).task,
      taskOfRun: (ref) => need().core.query.runs.get({ id: ref }).run.taskId,
      routeOfAsk: (ref) => need().core.query.asks.get(ref).ask.routeTo,
      taskOfWatch: (ref) => need().core.query.sources.watch(ref).taskId,
    },
  );
  const server = createSocketServer({
    dispatcher,
    identity: {
      userKey,
      verifyRunToken: (id, token) =>
        live === null ? null : live.runs.service.verifyToken(id, token),
    },
    terminal: {
      attach: (...a) => need().runs.terminal.attach(...a),
      input: (...a) => need().runs.terminal.input(...a),
      resize: (...a) => {
        need().runs.terminal.resize(...a);
      },
      setTakenOver: (...a) => {
        need().runs.terminal.setTakenOver(...a);
      },
      has: (...a) => need().runs.terminal.has(...a),
    },
    events: {
      read: (since) => need().core.query.events.read({ since, limit: 1000 }),
      onCommitted: (fn) => bus.on('core.events', fn),
    },
    buildHash: config.buildHash,
    daemonEpoch: () => epoch,
    log,
  });

  const acquired = await acquireSocket(server, config.socketPath);
  if (!acquired.ok) {
    server.close();
    return { started: false, reason: 'another_daemon' };
  }
  await restrictSocket(config.socketPath);

  // Migrations run inside openDb; the backup-before-migrate step (§7.2) comes with core's backup.
  const db = openDb(config.dbPath);
  const core = createCore(db);
  const startOut = core.cmd.meta.startDaemon(
    { actor: 'system', now: new Date().toISOString() },
    { version: config.buildHash },
  );
  epoch = startOut.result.epoch;
  bus.emit('core.events', startOut.events);
  // git removes worktrees, runs owns Claude trust: wired here so neither imports the other (§4.4).
  const late: { runs?: RunsDomain } = {};
  const git = createGitDomain({
    core,
    workspace: config.workspace,
    worktreesDir: config.worktreesDir,
    log,
    gitEnv: opts.hostEnv,
    onWorktreeRemoved: async (path) => {
      await late.runs?.revokeTrust(path);
    },
  });
  const runs = createRunsDomain({
    core,
    runsDir: config.runsDir,
    worktreesDir: config.worktreesDir,
    backupsDir: config.backupsDir,
    home: config.home,
    socketPath: config.socketPath,
    capPath: config.capPath,
    agentPath: config.claudePath,
    hostEnv: opts.hostEnv,
    bus,
    log,
    epoch: () => epoch,
    taskCwd: async (taskId) => (await git.worktrees.ensure(taskId)).path,
    approvalWaitMs: config.approvalWaitMs,
    ...(config.fakeAgent === undefined
      ? {}
      : { fakeAgent: { entry: config.fakeAgent, nodePath: process.execPath } }),
    ...opts.runs,
  });
  late.runs = runs;
  const routing = new AsksService({ core: () => core, runs: () => runs.service, bus, log });
  const subscriptions = new SubscriptionsService({
    core: () => core,
    runs: () => runs.service,
    leaderFor: (taskId) => routing.leaderFor(taskId),
    bus,
    log: log.child({ domain: 'subscriptions' }),
    coalesceMs: config.coalesceMs,
    minWakeIntervalMs: config.wakeMinIntervalMs,
  });
  const sources = createSourcesDomain({
    core: () => core,
    bus,
    log,
    hostEnv: opts.hostEnv,
    onBroken: (source, error) => {
      const out = core.cmd.asks.create(
        { actor: `source:${source.id}`, now: new Date().toISOString() },
        { kind: 'event', routeTo: 'user', body: brokenSourceAsk(source, error) },
      );
      bus.emit('core.events', out.events);
    },
  });
  live = { core, runs, git, sources, subscriptions };
  log.info('socket open; replaying spool and reconciling', {
    socket: config.socketPath,
    epoch,
    pid: process.pid,
  });

  let resolveDone: (code: number) => void = () => undefined;
  const done = new Promise<number>((r) => {
    resolveDone = r;
  });
  let stopping: Promise<number> | null = null;

  const shutdown = (reason: string, code = 0): Promise<number> => {
    stopping ??= (async () => {
      log.info('shutting down', { reason });
      phase = 'draining';
      clearInterval(ownerTimer);
      server.close();
      sources.stop();
      subscriptions.stop();
      await runs.stop('shutdown');
      db.close();
      // Never unlink a socket another daemon has bound in our place.
      if ((await stillOwner(config.socketPath, acquired.inode)) === 'yes') {
        await unlink(config.socketPath).catch(() => undefined);
      }
      resolveDone(code);
      return code;
    })();
    return stopping;
  };

  const ownerTimer = setInterval(() => {
    void stillOwner(config.socketPath, acquired.inode).then((s) => {
      if (s === 'replaced') void shutdown('socket taken over by another daemon', 0);
      // Deleted under us: nobody can reach us; exit non-zero so launchd restarts and rebinds.
      if (s === 'missing') void shutdown('socket file removed', 1);
    });
  }, opts.ownerCheckMs ?? 2000);
  ownerTimer.unref();

  try {
    const replayed = await replaySpool(
      config.spoolDir,
      (runId, event, payload, at) => {
        runs.service.ingestHook(runId, event, payload, at);
      },
      log,
    );
    const rec = await runs.reconcile();
    log.info('reconciled', { spooledSignals: replayed, ...rec });
  } catch (err) {
    log.error('startup reconciliation failed', errorFields(err));
  }
  if (config.githubWatch)
    await seedGithubWatch(core, bus, log, join(config.home, 'sources.seeded'));
  subscriptions.start();
  sources.start();
  phase = 'ready';
  log.info('ready');
  // Deletes that committed before a crash still owe their file removal (§5.9 step 3).
  runCleanups(live, undefined).catch((err: unknown) => {
    log.error('cleanup retry failed', errorFields(err));
  });

  return {
    started: true,
    daemon: {
      get phase() {
        return phase;
      },
      get epoch() {
        return epoch;
      },
      runs,
      git,
      core,
      bus,
      done,
      shutdown,
    },
  };
}

/** Files are the runs domain's, worktrees and branches the git domain's; each reports its items. */
async function runCleanups(live: Live, jobId: string | undefined): Promise<void> {
  await live.runs.service.runCleanups(jobId);
  for (const job of live.core.query.cleanup.pending()) {
    if (jobId !== undefined && job.id !== jobId) continue;
    const results = await live.git.worktrees.purge(job);
    if (results.length > 0)
      live.core.cmd.cleanup.report(
        { actor: 'system', now: new Date().toISOString() },
        { id: job.id, results },
      );
  }
}
