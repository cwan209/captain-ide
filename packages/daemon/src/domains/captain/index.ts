import { join } from 'node:path';
import type { Core } from '@captain/core';
import type { Bus } from '../../bus.ts';
import type { Logger } from '../../log.ts';
import type { RunsService } from '../runs/index.ts';
import { CaptainService } from './service.ts';

export { CaptainService, CAPTAIN_POLICY } from './service.ts';
export { Chat, wireText, type ChatRow } from './chat.ts';

export interface CaptainDomainOptions {
  core: Core;
  runs: RunsService;
  bus: Bus;
  log: Logger;
  home: string;
  workspace: string;
  model: string;
  checkpointEveryMs?: number;
  checkpointAtCtxPct?: number;
  askTtlMs?: number;
  schedulerOn?: boolean;
  tickMs?: number;
  replyLanguage?: () => 'zh' | 'en' | null;
}

export interface CaptainDomain {
  service: CaptainService;
  /** Startup, after reconcile: resume Captain if the last daemon left it running. */
  recover(): Promise<void>;
  /** Before the runs domain stops every process. */
  stop(): Promise<void>;
}

export function createCaptainDomain(opts: CaptainDomainOptions): CaptainDomain {
  const service = new CaptainService({
    core: () => opts.core,
    runs: opts.runs,
    bus: opts.bus,
    log: opts.log.child({ domain: 'captain' }),
    workspace: opts.workspace,
    model: opts.model,
    stateFile: join(opts.home, 'captain-resume.json'),
    home: opts.home,
    ...(opts.checkpointEveryMs === undefined ? {} : { checkpointEveryMs: opts.checkpointEveryMs }),
    ...(opts.checkpointAtCtxPct === undefined
      ? {}
      : { checkpointAtCtxPct: opts.checkpointAtCtxPct }),
    ...(opts.askTtlMs === undefined ? {} : { askTtlMs: opts.askTtlMs }),
    ...(opts.replyLanguage === undefined ? {} : { replyLanguage: opts.replyLanguage }),
    ...(opts.schedulerOn === undefined ? {} : { schedulerOn: opts.schedulerOn }),
  });
  return {
    service,
    recover: async () => {
      await service.recover();
      service.startCheckpointNudges(opts.tickMs);
    },
    stop: async () => {
      await service.beforeShutdown();
      service.dispose();
    },
  };
}
