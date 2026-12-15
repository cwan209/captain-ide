import {
  CaptainError,
  SourceIdSchema,
  WatchSchema,
  type Actor,
  type Change,
  type Match,
  type Source,
  type SourceKindName,
  type Watch,
  type WatchAction,
} from '@captain/protocol';
import { diff, resolveId } from '../../sql.ts';
import { command } from '../../tx.ts';
import { loadTask } from '../tasks/rows.ts';
import { itemStates, loadSource, loadWatch } from './rows.ts';

/** Seen observation keys kept per item: enough to never repeat a recent one, bounded in size. */
const SEEN_KEEP = 200;

export interface AddSourceParams {
  name: string;
  kind: SourceKindName;
  config?: Record<string, unknown> | undefined;
  watch?: string[] | undefined;
  intervalSec?: number | undefined;
}

export const add = command('source.add', (tx, p: AddSourceParams): { source: Source } => {
  const { db, ctx } = tx;
  if (db.prepare('SELECT 1 FROM sources WHERE name = ?').get(p.name) !== undefined) {
    throw new CaptainError('conflict', `a source named ${p.name} exists`);
  }
  const source: Source = {
    id: SourceIdSchema.parse(tx.newId('source')),
    name: p.name,
    kind: p.kind,
    config: p.config ?? {},
    watch: p.watch ?? null,
    intervalSec: p.intervalSec ?? 300,
    enabled: true,
    state: 'ok',
    lastError: null,
    lastPolledAt: null,
    createdAt: ctx.now,
  };
  db.prepare(
    `INSERT INTO sources (id, name, kind, config, watch, interval_sec, enabled, state, created_at)
     VALUES (?, ?, ?, ?, ?, ?, 1, 'ok', ?)`,
  ).run(
    source.id,
    source.name,
    source.kind,
    JSON.stringify(source.config),
    source.watch === null ? null : JSON.stringify(source.watch),
    source.intervalSec,
    source.createdAt,
  );
  tx.emit({ type: 'source.added', entity: 'source', entityId: source.id, payload: { source } });
  return { source };
});

export const set = command(
  'source.set',
  (
    tx,
    p: {
      source: string;
      enabled?: boolean | undefined;
      intervalSec?: number | undefined;
      config?: Record<string, unknown> | undefined;
    },
  ): { source: Source } => {
    const before = loadSource(tx.db, p.source);
    const after: Source = {
      ...before,
      ...(p.enabled === undefined ? {} : { enabled: p.enabled }),
      ...(p.intervalSec === undefined ? {} : { intervalSec: p.intervalSec }),
      ...(p.config === undefined ? {} : { config: p.config }),
    };
    writeSource(tx, before, after);
    return { source: after };
  },
);

/** Poll outcome bookkeeping: an error state is written once, not on every failing retry. */
export const pollFailed = command(
  'source.pollFailed',
  (tx, p: { source: string; error: string; state: 'error' | 'backoff' }): { source: Source } => {
    const before = loadSource(tx.db, p.source);
    const after: Source = { ...before, state: p.state, lastError: p.error.slice(0, 500) };
    writeSource(tx, before, after);
    return { source: after };
  },
);

function writeSource(
  tx: Parameters<Parameters<typeof command>[1]>[0],
  before: Source,
  after: Source,
) {
  const d = diff(before, after);
  if (d === null) return;
  tx.db
    .prepare(
      `UPDATE sources SET config = ?, interval_sec = ?, enabled = ?, state = ?, last_error = ?,
       last_polled_at = ? WHERE id = ?`,
    )
    .run(
      JSON.stringify(after.config),
      after.intervalSec,
      after.enabled ? 1 : 0,
      after.state,
      after.lastError,
      after.lastPolledAt,
      after.id,
    );
  // last_polled_at alone is bookkeeping, not history.
  const keys = Object.keys(d.after).filter((k) => k !== 'lastPolledAt');
  if (keys.length > 0) {
    tx.emit({ type: 'source.updated', entity: 'source', entityId: after.id, payload: d });
  }
}

export const remove = command(
  'source.remove',
  (tx, p: { source: string }): { removed: boolean; subscriptionsRemoved: number } => {
    const s = loadSource(tx.db, p.source);
    const subs = tx.db.prepare('DELETE FROM subscriptions WHERE source_id = ?').run(s.id).changes;
    tx.db.prepare('DELETE FROM watch_state WHERE source_id = ?').run(s.id);
    tx.db.prepare('DELETE FROM sources WHERE id = ?').run(s.id);
    tx.emit({
      type: 'source.removed',
      entity: 'source',
      entityId: s.id,
      payload: { name: s.name, subscriptionsRemoved: subs },
    });
    return { removed: true, subscriptionsRemoved: subs };
  },
);

export interface ObservedItem {
  key: string;
  snapshot: unknown;
  version?: string | null | undefined;
}

export interface ObserveParams {
  source: string;
  /** The full snapshot this poll returned. Items absent from it lose their state. */
  items: readonly ObservedItem[];
  /** Changes the daemon computed against the previous snapshot. */
  changes: readonly { itemKey: string; change: Change }[];
}

/**
 * Commit one poll (§14.3) in one transaction: new snapshots, and an event for every change whose
 * observation key this item has never had. The first poll of a source is a baseline: it records
 * keys and emits nothing, so adding a source does not replay its history.
 */
export const observe = command(
  'source.observe',
  (tx, p: ObserveParams): { baseline: boolean; fresh: { itemKey: string; change: Change }[] } => {
    const { db, ctx } = tx;
    const source = loadSource(db, p.source);
    const baseline = source.lastPolledAt === null;
    const prev = itemStates(db, source.id);
    const seen = new Map<string, string[]>();
    for (const it of p.items) seen.set(it.key, [...(prev.get(it.key)?.seenKeys ?? [])]);
    const fresh: { itemKey: string; change: Change }[] = [];
    const actor: Actor = `source:${source.id}`;
    for (const c of p.changes) {
      const keys = seen.get(c.itemKey) ?? [...(prev.get(c.itemKey)?.seenKeys ?? [])];
      if (keys.includes(c.change.observationKey)) continue;
      keys.push(c.change.observationKey);
      seen.set(c.itemKey, keys);
      if (baseline) continue;
      fresh.push(c);
      tx.emit({
        type: 'source.observed',
        entity: 'source',
        entityId: source.id,
        payload: { source: source.name, itemKey: c.itemKey, change: c.change, actor },
      });
    }
    const keep = new Set(p.items.map((i) => i.key));
    for (const key of prev.keys()) {
      if (!keep.has(key)) {
        db.prepare('DELETE FROM watch_state WHERE source_id = ? AND item_key = ?').run(
          source.id,
          key,
        );
      }
    }
    const upsert = db.prepare(
      `INSERT INTO watch_state (source_id, item_key, snapshot, version, seen_keys, polled_at)
       VALUES (?, ?, ?, ?, ?, ?)
       ON CONFLICT(source_id, item_key) DO UPDATE SET snapshot = excluded.snapshot,
         version = excluded.version, seen_keys = excluded.seen_keys, polled_at = excluded.polled_at`,
    );
    for (const it of p.items) {
      upsert.run(
        source.id,
        it.key,
        JSON.stringify(it.snapshot),
        it.version ?? null,
        JSON.stringify((seen.get(it.key) ?? []).slice(-SEEN_KEEP)),
        ctx.now,
      );
    }
    db.prepare(
      "UPDATE sources SET last_polled_at = ?, state = 'ok', last_error = NULL WHERE id = ?",
    ).run(ctx.now, source.id);
    if (source.state !== 'ok') {
      tx.emit({
        type: 'source.updated',
        entity: 'source',
        entityId: source.id,
        payload: { before: { state: source.state }, after: { state: 'ok' } },
      });
    }
    return { baseline, fresh };
  },
);

export interface AddWatchParams {
  taskId?: string | undefined;
  source?: string | undefined;
  match: Match;
  actions: WatchAction[];
  until?: Watch['until'] | undefined;
}

export const addWatch = command('watch.add', (tx, p: AddWatchParams): { subscription: Watch } => {
  const { db, ctx } = tx;
  const taskId = p.taskId === undefined ? null : loadTask(db, resolveId(db, 'task', p.taskId)).id;
  const sourceId = p.source === undefined ? null : loadSource(db, p.source).id;
  const sub = WatchSchema.parse({
    id: tx.newId('subscription'),
    taskId,
    sourceId,
    match: p.match,
    actions: p.actions,
    createdBy: ctx.actor,
    until: p.until ?? (taskId === null ? 'forever' : 'task_closed'),
    paused: false,
    createdAt: ctx.now,
  });
  db.prepare(
    `INSERT INTO subscriptions (id, task_id, source_id, match, actions, created_by, until, paused, created_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, 0, ?)`,
  ).run(
    sub.id,
    sub.taskId,
    sub.sourceId,
    JSON.stringify(sub.match),
    JSON.stringify(sub.actions),
    sub.createdBy,
    sub.until,
    sub.createdAt,
  );
  tx.emit({
    type: 'subscription.added',
    entity: 'subscription',
    entityId: sub.id,
    payload: { subscription: sub },
  });
  return { subscription: sub };
});

export const removeWatch = command(
  'watch.remove',
  (tx, p: { id: string }): { removed: boolean } => {
    const sub = loadWatch(tx.db, resolveId(tx.db, 'subscription', p.id));
    tx.db.prepare('DELETE FROM subscriptions WHERE id = ?').run(sub.id);
    tx.emit({
      type: 'subscription.removed',
      entity: 'subscription',
      entityId: sub.id,
      payload: { taskId: sub.taskId },
    });
    return { removed: true };
  },
);

/** Audit record: what a matching change made happen (§14.4). */
export const fired = command(
  'subscription.fired',
  (
    tx,
    p: { id: string; itemKey: string; observationKey: string; actions: string[] },
  ): { ok: true } => {
    tx.emit({
      type: 'subscription.fired',
      entity: 'subscription',
      entityId: p.id,
      payload: { itemKey: p.itemKey, observationKey: p.observationKey, actions: p.actions },
    });
    return { ok: true };
  },
);
