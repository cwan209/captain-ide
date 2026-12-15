import type { Db } from '../../db/types.ts';
import { command } from '../../tx.ts';

/**
 * Each daemon start gets the next epoch (§5.3): the reconciler tells this start's processes from
 * the ones a previous daemon left behind by it.
 */
export const startDaemon = command(
  'daemon.start',
  (tx, p: { version: string }): { epoch: number; afterCrash: boolean; recentCrashes: string[] } => {
    const prevEpoch = Number.parseInt(getMeta(tx.db, 'daemon_epoch') ?? '0', 10);
    const epoch = prevEpoch + 1;
    setMeta(tx.db, 'daemon_epoch', String(epoch));
    // Every start is a new process, so crash counting lives here, not in memory (§7.2 step 2): the
    // previous daemon either recorded a clean exit for its epoch or it crashed.
    const afterCrash = prevEpoch > 0 && getMeta(tx.db, 'clean_exit_epoch') !== String(prevEpoch);
    const before = parseList(getMeta(tx.db, 'crash_times'));
    const recentCrashes = afterCrash ? [...before, tx.ctx.now].slice(-10) : before;
    setMeta(tx.db, 'crash_times', JSON.stringify(recentCrashes));
    tx.emit({
      type: 'daemon.started',
      entity: 'daemon',
      entityId: 'daemon',
      payload: { epoch, version: p.version },
    });
    return { epoch, afterCrash, recentCrashes };
  },
);

/** Shutdown finished cleanly: the next start is not counted as a crash. */
export const cleanExit = command('daemon.cleanExit', (tx, p: { epoch: number }): object => {
  setMeta(tx.db, 'clean_exit_epoch', String(p.epoch));
  return {};
});

function getMeta(db: Db, k: string): string | null {
  const v: unknown = db.prepare('SELECT v FROM meta WHERE k = ?').pluck().get(k);
  return typeof v === 'string' ? v : null;
}

function setMeta(db: Db, k: string, v: string): void {
  db.prepare(
    'INSERT INTO meta (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v',
  ).run(k, v);
}

function parseList(text: string | null): string[] {
  if (text === null) return [];
  try {
    const v: unknown = JSON.parse(text);
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

/** Idempotency records are kept 7 days (§5.1). Housekeeping, so no event. */
export const pruneIdempotency = command(
  'meta.pruneIdempotency',
  (tx, p: { olderThan: string }): { removed: number } => {
    const res = tx.db.prepare('DELETE FROM idempotency WHERE ts < ?').run(p.olderThan);
    return { removed: res.changes };
  },
);
