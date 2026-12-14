import { claudeCodeAdapter, type Adapter } from '@captain/adapters';
import type { Bus } from '../../bus.ts';
import type { Logger } from '../../log.ts';
import { RunsService } from './service.ts';
import { MemoryRunStore, type RunStore } from './store.ts';
import { Supervisor } from './supervisor.ts';
import { claudeTrust, type TrustState } from './trust.ts';

export { reapOrphans } from './reconciler.ts';
export { RunsService, type SendOutcome, type StartRunRequest } from './service.ts';
export { replaySpool, SpoolLineSchema, type SpoolLine } from './spool.ts';
export { MemoryRunStore, type RunStore } from './store.ts';
export type { Snapshot } from './screen.ts';
export type { ExitInfo, TerminalSink } from './supervisor.ts';

export interface RunsDomainOptions {
  runsDir: string;
  home: string;
  socketPath: string;
  capPath: string;
  agentPath?: string | undefined;
  hostEnv: Readonly<Record<string, string | undefined>>;
  bus: Bus;
  log: Logger;
  store?: RunStore;
  adapters?: ReadonlyMap<string, Adapter>;
  trust?: (dir: string) => Promise<TrustState>;
  graceMs?: number;
  probeDelayMs?: number;
}

export interface RunsDomain {
  service: RunsService;
  /** Terminal attach for the server's terminal connections. */
  terminal: Pick<Supervisor, 'attach' | 'input' | 'resize' | 'setTakenOver' | 'has'>;
  stop(reason: 'drain' | 'shutdown'): Promise<void>;
}

export function createRunsDomain(opts: RunsDomainOptions): RunsDomain {
  // Supervisor hooks call into the service, which needs the supervisor: break the cycle late.
  const ref: { service?: RunsService } = {};
  const hostHome = opts.hostEnv['HOME'] ?? '';
  const supervisor = new Supervisor({
    runsDir: opts.runsDir,
    log: opts.log.child({ domain: 'runs' }),
    trust: opts.trust ?? ((dir) => claudeTrust(dir, hostHome)),
    ...(opts.graceMs === undefined ? {} : { graceMs: opts.graceMs }),
    hooks: {
      streamLine: (runId, data) => ref.service?.onStreamLine(runId, data),
      screenChanged: (runId) => ref.service?.onScreenChanged(runId),
      exited: (runId, info) => ref.service?.onExited(runId, info),
    },
  });
  const service = new RunsService({
    store: opts.store ?? new MemoryRunStore(),
    supervisor,
    adapters: opts.adapters ?? new Map([[claudeCodeAdapter.id, claudeCodeAdapter]]),
    bus: opts.bus,
    log: opts.log.child({ domain: 'runs' }),
    env: {
      home: opts.home,
      socketPath: opts.socketPath,
      capPath: opts.capPath,
      agentPath: opts.agentPath,
      hostEnv: opts.hostEnv,
    },
    ...(opts.probeDelayMs === undefined ? {} : { probeDelayMs: opts.probeDelayMs }),
  });
  ref.service = service;
  return {
    service,
    terminal: supervisor,
    stop: async () => {
      await supervisor.stopAll();
    },
  };
}
