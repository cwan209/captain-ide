import type { Core } from '@captain/core';
import type { Source } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import type { Logger } from '../../log.ts';
import type { SourcesService } from './service.ts';

export interface SchedulerDeps {
  core(): Core;
  service: SourcesService;
  bus: Bus;
  log: Logger;
  /** Called once when a source goes into `error`, so the person hears about it once (§14.3). */
  onBroken(source: Source, error: string): void;
  random?: () => number;
}

/** Failures in a row before `backoff` becomes `error` (and one ask is raised). */
const ERROR_AFTER = 3;
const MAX_BACKOFF_MS = 60 * 60_000;

/**
 * Polls each enabled source every interval ±10 % (§14.3), backs off exponentially on failure, and
 * skips sources nobody subscribes to. Timers are re-planned whenever sources or subscriptions change.
 */
export class SourceScheduler {
  private readonly d: SchedulerDeps;
  private readonly timers = new Map<string, NodeJS.Timeout>();
  private readonly failures = new Map<string, number>();
  private stopped = true;
  private off: (() => void) | null = null;

  constructor(deps: SchedulerDeps) {
    this.d = deps;
  }

  start(): void {
    this.stopped = false;
    this.off = this.d.bus.on('core.events', (events) => {
      if (
        events.some(
          (e) =>
            e.type === 'source.added' ||
            e.type === 'source.updated' ||
            e.type === 'source.removed' ||
            e.type === 'subscription.added' ||
            e.type === 'subscription.removed',
        )
      ) {
        this.replan();
      }
    });
    this.replan();
  }

  stop(): void {
    this.stopped = true;
    this.off?.();
    for (const t of this.timers.values()) clearTimeout(t);
    this.timers.clear();
  }

  /** Sources somebody listens to: a subscription names them, or listens to any source. */
  private used(): Set<string> {
    const subs = this.d
      .core()
      .query.sources.watches({})
      .items.filter((s) => !s.paused);
    const out = new Set<string>();
    const all = subs.some((s) => s.sourceId === null);
    for (const src of this.d.service.list()) {
      if (all || subs.some((s) => s.sourceId === src.id)) out.add(src.id);
    }
    return out;
  }

  private replan(): void {
    if (this.stopped) return;
    const used = this.used();
    const wanted = new Map<string, Source>(
      this.d.service
        .list()
        .filter((s) => s.enabled && used.has(s.id))
        .map((s) => [s.id, s]),
    );
    for (const [id, t] of this.timers) {
      if (!wanted.has(id)) {
        clearTimeout(t);
        this.timers.delete(id);
      }
    }
    for (const s of wanted.values()) {
      if (!this.timers.has(s.id)) this.plan(s, s.lastPolledAt === null ? 0 : this.delay(s));
    }
  }

  /** Re-read after an await: stop() may have run meanwhile. */
  private running(): boolean {
    return !this.stopped;
  }

  private delay(s: Source): number {
    const base = s.intervalSec * 1000;
    const fails = this.failures.get(s.id) ?? 0;
    const backoff = fails === 0 ? base : Math.min(MAX_BACKOFF_MS, base * 2 ** fails);
    const jitter = (this.d.random?.() ?? Math.random()) * 0.2 - 0.1;
    return Math.max(1000, Math.round(backoff * (1 + jitter)));
  }

  private plan(s: Source, ms: number): void {
    const t = setTimeout(() => {
      this.timers.delete(s.id);
      void this.tick(s.id);
    }, ms);
    t.unref();
    this.timers.set(s.id, t);
  }

  private async tick(id: string): Promise<void> {
    if (this.stopped) return;
    let source: Source;
    try {
      source = this.d.core().query.sources.get(id);
    } catch {
      return; // removed meanwhile
    }
    if (!source.enabled) return;
    try {
      await this.d.service.poll(source.id);
      this.failures.delete(source.id);
    } catch (err) {
      const fails = (this.failures.get(source.id) ?? 0) + 1;
      this.failures.set(source.id, fails);
      const broken = fails >= ERROR_AFTER;
      const after = this.d.service.failed(source.id, err, broken ? 'error' : 'backoff');
      if (broken && source.state !== 'error') {
        this.d.onBroken(after, after.lastError ?? 'unknown error');
      }
    }
    if (!this.running() || this.timers.has(id)) return;
    try {
      const now = this.d.core().query.sources.get(id);
      if (now.enabled && this.used().has(id)) this.plan(now, this.delay(now));
    } catch {
      /* removed */
    }
  }
}
