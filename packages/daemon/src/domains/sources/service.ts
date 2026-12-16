import type { Core, CommandOutput, Ctx } from '@captain/core';
import {
  CaptainError,
  type Change,
  type ParsedParamsOf,
  type ResultOf,
  type Source,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { prKeyOf, prResult, type PrSighting } from './prStatus.ts';
import { SOURCE_KINDS } from './registry.ts';
import type { PollContext } from './types.ts';

export interface SourcesServiceDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  gh: PollContext['gh'];
  now?: () => string;
  /** Per-poll timeout. */
  pollTimeoutMs?: number;
}

export interface PollOutcome {
  items: number;
  baseline: boolean;
  changes: (Change & { itemKey: string })[];
}

/**
 * Source use cases (§14.3): manage sources and run one poll — fetch, compare with the last
 * snapshot, and commit snapshot plus new changes in one core transaction. Scheduling is the
 * scheduler's; reacting to changes is the subscriptions domain's (it listens on the bus).
 */
export class SourcesService {
  private readonly d: SourcesServiceDeps;
  private readonly inFlight = new Map<string, Promise<PollOutcome>>();

  constructor(deps: SourcesServiceDeps) {
    this.d = deps;
  }

  private now(): string {
    return this.d.now?.() ?? new Date().toISOString();
  }

  private publish<R>(out: CommandOutput<R>, ctx?: Ctx): R {
    if (ctx?.dryRun !== true && out.events.length > 0) this.d.bus.emit('core.events', out.events);
    return out.result;
  }

  add(ctx: Ctx, p: ParsedParamsOf<'source.add'>): { source: Source } {
    const kind = SOURCE_KINDS[p.kind];
    const cfg = kind.config.safeParse(p.config ?? {});
    if (!cfg.success) {
      throw new CaptainError('validation', `invalid ${p.kind} config`, undefined, cfg.error.issues);
    }
    return this.publish(
      this.d.core().cmd.sources.add(ctx, {
        name: p.name,
        kind: p.kind,
        config: p.config ?? {},
        watch: p.watch,
        intervalSec: p.intervalSec,
      }),
      ctx,
    );
  }

  set(ctx: Ctx, p: ParsedParamsOf<'source.set'>): { source: Source } {
    if (p.config !== undefined) {
      const s = this.d.core().query.sources.get(p.source);
      const cfg = SOURCE_KINDS[s.kind].config.safeParse(p.config);
      if (!cfg.success) {
        throw new CaptainError(
          'validation',
          `invalid ${s.kind} config`,
          undefined,
          cfg.error.issues,
        );
      }
    }
    return this.publish(this.d.core().cmd.sources.set(ctx, p), ctx);
  }

  remove(ctx: Ctx, p: ParsedParamsOf<'source.remove'>): ResultOf<'source.remove'> {
    return this.publish(this.d.core().cmd.sources.remove(ctx, p), ctx);
  }

  list(): Source[] {
    return this.d.core().query.sources.list().items;
  }

  /** `source.pr`: what the github-pr sources last saw of one PR. Reads only; never calls GitHub. */
  pr(input: string): ResultOf<'source.pr'> {
    const key = prKeyOf(input);
    if (key === null) {
      throw new CaptainError('validation', `not a PR: ${input} (want owner/repo#12 or its URL)`);
    }
    const seen: PrSighting[] = [];
    // github-pr is the only kind in v1; another kind's snapshot under this key fails prStatusOf.
    for (const source of this.list()) {
      const it = this.d.core().query.sources.items(source.id).get(key);
      if (it !== undefined) seen.push({ source, polledAt: it.polledAt, snapshot: it.snapshot });
    }
    return prResult(key, seen, this.now());
  }

  /** One poll now. Concurrent polls of one source share the same run. */
  poll(ref: string, opts: { dryRun?: boolean } = {}): Promise<PollOutcome> {
    const source = this.d.core().query.sources.get(ref);
    if (opts.dryRun === true) return this.pollOnce(source, true);
    const running = this.inFlight.get(source.id);
    if (running !== undefined) return running;
    const p = this.pollOnce(source, false).finally(() => this.inFlight.delete(source.id));
    this.inFlight.set(source.id, p);
    return p;
  }

  private async pollOnce(source: Source, dryRun: boolean): Promise<PollOutcome> {
    const kind = SOURCE_KINDS[source.kind];
    const cfg = kind.config.parse(source.config);
    const prev = this.d.core().query.sources.items(source.id);
    const abort = new AbortController();
    const timer = setTimeout(() => {
      abort.abort();
    }, this.d.pollTimeoutMs ?? 60_000);
    let polled;
    try {
      polled = await kind.poll(cfg, {
        knownKeys: [...prev.keys()],
        previous: (k) => prev.get(k)?.snapshot,
        gh: this.d.gh,
        signal: abort.signal,
      });
    } finally {
      clearTimeout(timer);
    }
    const changes: { itemKey: string; change: Change }[] = [];
    for (const p of polled) {
      const before = prev.get(p.key);
      if (before !== undefined && p.version !== undefined && before.version === p.version) continue;
      for (const change of kind.diff(before?.snapshot, p.item)) {
        changes.push({ itemKey: p.key, change });
      }
    }
    if (dryRun) {
      const baseline = source.lastPolledAt === null;
      const fresh = changes.filter(
        (c) => !(prev.get(c.itemKey)?.seenKeys ?? []).includes(c.change.observationKey),
      );
      return {
        items: polled.length,
        baseline,
        changes: baseline ? [] : fresh.map((c) => ({ ...c.change, itemKey: c.itemKey })),
      };
    }
    const ctx: Ctx = { actor: `source:${source.id}`, now: this.now() };
    const out = this.publish(
      this.d.core().cmd.sources.observe(ctx, {
        source: source.id,
        items: polled.map((p) => ({ key: p.key, snapshot: p.item, version: p.version })),
        changes,
      }),
      ctx,
    );
    this.d.bus.emit('source.polled', { sourceId: source.id });
    return {
      items: polled.length,
      baseline: out.baseline,
      changes: out.fresh.map((c) => ({ ...c.change, itemKey: c.itemKey })),
    };
  }

  /** A failed poll: recorded on the source; the scheduler decides on backoff and asks. */
  failed(ref: string, err: unknown, state: 'error' | 'backoff'): Source {
    const message = err instanceof Error ? err.message : String(err);
    this.d.log.warn('source poll failed', { source: ref, state, ...errorFields(err) });
    return this.publish(
      this.d.core().cmd.sources.pollFailed(
        { actor: 'system', now: this.now() },
        {
          source: ref,
          error: message,
          state,
        },
      ),
    ).source;
  }
}
