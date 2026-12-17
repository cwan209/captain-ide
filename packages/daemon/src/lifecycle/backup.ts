import { backupDb, listBackups, type BackupInfo, type Db } from '@captain/core';
import type { Clock } from '../clock.ts';
import type { DaemonConfig } from '../config.ts';
import { errorFields, type Logger } from '../log.ts';

/** How often the schedule looks whether a backup is due. */
const CHECK_EVERY_MS = 3_600_000;

export interface DbBackupsOptions {
  db: Db;
  dir: string;
  config: DaemonConfig['dbBackup'];
  clock: Clock;
  log: Logger;
}

/**
 * The daily DB backup (§5.7). It checks every hour (and when a test moves the clock) whether the
 * newest daily backup is older than the interval, rather than sleeping a whole day: a timer that
 * long drifts across a laptop's sleep, and a daemon restarted daily would never reach it.
 */
export class DbBackups {
  private readonly o: DbBackupsOptions;
  private running: Promise<{ backup: BackupInfo; pruned: string[] }> | null = null;
  private timers: NodeJS.Timeout[] = [];
  private offAdvance: (() => void) | null = null;

  constructor(o: DbBackupsOptions) {
    this.o = o;
  }

  list(): BackupInfo[] {
    return listBackups(this.o.dir);
  }

  /** What `db.backups` answers. */
  overview(): {
    dir: string;
    items: BackupInfo[];
    auto: { enabled: boolean; keep: number; intervalMinutes: number };
  } {
    const c = this.o.config;
    return {
      dir: this.o.dir,
      items: this.list(),
      auto: { enabled: c.enabled, keep: c.keep, intervalMinutes: c.intervalMs / 60_000 },
    };
  }

  /** Newest daily backup, or null. */
  latest(): BackupInfo | null {
    return this.list().find((b) => b.kind === 'daily') ?? null;
  }

  due(): boolean {
    const last = this.latest();
    return last === null || this.o.clock.nowMs() - Date.parse(last.at) >= this.o.config.intervalMs;
  }

  /** One backup at a time: a second request while one runs gets the same result. */
  run(): Promise<{ backup: BackupInfo; pruned: string[] }> {
    this.running ??= backupDb(this.o.db, this.o.dir, {
      now: new Date(this.o.clock.nowMs()),
      keep: this.o.config.keep,
    })
      .then((r) => {
        this.o.log.info('db backup written', {
          path: r.backup.path,
          bytes: r.backup.bytes,
          pruned: r.pruned.length,
        });
        return r;
      })
      .finally(() => {
        this.running = null;
      });
    return this.running;
  }

  /** Starts the schedule when it is enabled; never delays readiness. */
  start(): void {
    if (!this.o.config.enabled) return;
    const first = setTimeout(() => {
      this.check();
    }, this.o.config.startDelayMs);
    first.unref();
    const every = setInterval(
      () => {
        this.check();
      },
      Math.min(CHECK_EVERY_MS, this.o.config.intervalMs),
    );
    every.unref();
    this.timers = [first, every];
    this.offAdvance = this.o.clock.onAdvance(() => {
      this.check();
    });
  }

  /** Stops the schedule and waits for a backup in flight, so the DB can close under it. */
  async stop(): Promise<void> {
    for (const t of this.timers) clearTimeout(t);
    this.timers = [];
    this.offAdvance?.();
    this.offAdvance = null;
    await this.running?.catch(() => undefined);
  }

  private check(): void {
    if (this.running !== null || !this.due()) return;
    this.run().catch((err: unknown) => {
      this.o.log.error('db backup failed', errorFields(err));
    });
  }
}
