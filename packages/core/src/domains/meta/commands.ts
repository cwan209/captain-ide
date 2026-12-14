import { command } from '../../tx.ts';

/**
 * Each daemon start gets the next epoch (§5.3): the reconciler tells this start's processes from
 * the ones a previous daemon left behind by it.
 */
export const startDaemon = command(
  'daemon.start',
  (tx, p: { version: string }): { epoch: number } => {
    const prev: unknown = tx.db
      .prepare("SELECT v FROM meta WHERE k = 'daemon_epoch'")
      .pluck()
      .get();
    const epoch = (typeof prev === 'string' ? Number.parseInt(prev, 10) : 0) + 1;
    tx.db
      .prepare(
        "INSERT INTO meta (k, v) VALUES ('daemon_epoch', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
      )
      .run(String(epoch));
    tx.emit({
      type: 'daemon.started',
      entity: 'daemon',
      entityId: 'daemon',
      payload: { epoch, version: p.version },
    });
    return { epoch };
  },
);

/** Idempotency records are kept 7 days (§5.1). Housekeeping, so no event. */
export const pruneIdempotency = command(
  'meta.pruneIdempotency',
  (tx, p: { olderThan: string }): { removed: number } => {
    const res = tx.db.prepare('DELETE FROM idempotency WHERE ts < ?').run(p.olderThan);
    return { removed: res.changes };
  },
);
