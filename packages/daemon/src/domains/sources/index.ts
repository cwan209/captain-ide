import type { Core } from '@captain/core';
import type { Source } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import type { Logger } from '../../log.ts';
import { runGh } from '../git/index.ts';
import { SourceScheduler } from './scheduler.ts';
import { SourcesService } from './service.ts';
import type { PollContext } from './types.ts';

export { SourcesService, type PollOutcome } from './service.ts';
export { SOURCE_KINDS } from './registry.ts';
export { seedGithubWatch, brokenSourceAsk, GLOBAL_PR_KINDS } from './defaults.ts';

export interface SourcesDomainOptions {
  core(): Core;
  bus: Bus;
  log: Logger;
  hostEnv: Readonly<Record<string, string | undefined>>;
  onBroken(source: Source, error: string): void;
  gh?: PollContext['gh'];
}

export interface SourcesDomain {
  service: SourcesService;
  start(): void;
  stop(): void;
}

export function createSourcesDomain(opts: SourcesDomainOptions): SourcesDomain {
  const log = opts.log.child({ domain: 'sources' });
  const service = new SourcesService({
    core: () => opts.core(),
    bus: opts.bus,
    log,
    gh:
      opts.gh ??
      ((args, input) =>
        runGh(args, { env: opts.hostEnv, ...(input === undefined ? {} : { input }) })),
  });
  const scheduler = new SourceScheduler({
    core: () => opts.core(),
    service,
    bus: opts.bus,
    log,
    onBroken: (source, error) => {
      opts.onBroken(source, error);
    },
  });
  return {
    service,
    start: () => {
      scheduler.start();
    },
    stop: () => {
      scheduler.stop();
    },
  };
}
