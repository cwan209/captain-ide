import { mkdir, readFile, unlink, writeFile } from 'node:fs/promises';
import type { DaemonPhase } from '@captain/protocol';
import { Bus } from '../bus.ts';
import type { DaemonConfig } from '../config.ts';
import {
  createRunsDomain,
  reapOrphans,
  replaySpool,
  type RunsDomainOptions,
} from '../domains/runs/index.ts';
import { errorFields, type Logger } from '../log.ts';
import { createDispatcher } from '../server/dispatch.ts';
import { createHandlers } from '../server/handlers.ts';
import { loadOrCreateUserKey } from '../server/identity.ts';
import { createSocketServer, restrictSocket } from '../server/socketServer.ts';
import { acquireSocket, stillOwner } from './singleInstance.ts';

export interface Daemon {
  readonly phase: DaemonPhase;
  readonly epoch: number;
  readonly runs: ReturnType<typeof createRunsDomain>;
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
  /** Overrides for tests (fake adapters, trust checks, timings). */
  runs?: Partial<RunsDomainOptions>;
  ownerCheckMs?: number;
}

async function bumpEpoch(path: string): Promise<number> {
  let prev = 0;
  try {
    prev = Number.parseInt(await readFile(path, 'utf8'), 10) || 0;
  } catch {
    /* first start */
  }
  // Moves to meta.daemon_epoch once core lands.
  const next = prev + 1;
  await writeFile(path, `${next}\n`, { mode: 0o600 });
  return next;
}

/**
 * Startup order (§7.2): single instance → epoch → socket open for status and hooks only → replay
 * spooled hooks → reconcile → serve everything. DB open and migrations slot in before the socket
 * once core lands.
 */
export async function startDaemon(config: DaemonConfig, opts: StartOptions): Promise<StartOutcome> {
  const log = opts.log;
  for (const dir of [config.home, config.runsDir, config.spoolDir, config.logsDir]) {
    await mkdir(dir, { recursive: true, mode: 0o700 });
  }
  const userKey = await loadOrCreateUserKey(config.userKeyPath);
  const bus = new Bus();
  const runs = createRunsDomain({
    runsDir: config.runsDir,
    home: config.home,
    socketPath: config.socketPath,
    capPath: config.capPath,
    agentPath: config.claudePath,
    hostEnv: opts.hostEnv,
    bus,
    log,
    ...opts.runs,
  });

  let phase: DaemonPhase = 'starting';
  let epoch = 0;
  const startedAt = new Date().toISOString();
  const dispatcher = createDispatcher(
    createHandlers({
      runs: runs.service,
      status: () => ({
        buildHash: config.buildHash,
        daemonEpoch: epoch,
        phase,
        pid: process.pid,
        startedAt,
      }),
    }),
    () => phase,
    log,
  );
  const server = createSocketServer({
    dispatcher,
    identity: { userKey, verifyRunToken: (id, token) => runs.service.verifyToken(id, token) },
    terminal: runs.terminal,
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
  epoch = await bumpEpoch(config.epochPath);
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
      await runs.stop('shutdown');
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
    const orphans = await reapOrphans(config.runsDir, log, { graceMs: opts.runs?.graceMs ?? 5000 });
    log.info('reconciled', { spooledSignals: replayed, orphanedRuns: orphans.length });
  } catch (err) {
    log.error('startup reconciliation failed', errorFields(err));
  }
  phase = 'ready';
  log.info('ready');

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
      bus,
      done,
      shutdown,
    },
  };
}
