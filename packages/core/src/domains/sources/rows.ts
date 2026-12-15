import {
  CaptainError,
  SourceSchema,
  WatchSchema,
  type Source,
  type Watch,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord, fromRow } from '../../sql.ts';

const SOURCE_SELECT = `SELECT id, name, kind, config, watch, interval_sec, enabled, state, last_error,
  last_polled_at, created_at FROM sources`;
const WATCH_SELECT = `SELECT id, task_id, source_id, match, actions, created_by, until, paused,
  created_at FROM subscriptions`;

const json = (v: unknown): unknown => (typeof v === 'string' ? JSON.parse(v) : v);

export function sourceFromRow(row: unknown): Source {
  const r = fromRow(row);
  return SourceSchema.parse({ ...r, config: json(r['config']), watch: json(r['watch']) });
}

export function watchFromRow(row: unknown): Watch {
  const r = fromRow(row);
  return WatchSchema.parse({ ...r, match: json(r['match']), actions: json(r['actions']) });
}

/** By name (`gh-mine`) or id / unique id fragment (`s_…`). */
export function loadSource(db: Db, ref: string): Source {
  const byName: unknown = db.prepare(`${SOURCE_SELECT} WHERE name = ?`).get(ref);
  if (byName !== undefined) return sourceFromRow(byName);
  if (/^s_[0-9a-f]{4,32}$/.test(ref)) {
    const rows = db
      .prepare(`${SOURCE_SELECT} WHERE id LIKE ? OR id LIKE ? LIMIT 2`)
      .all(`${ref}%`, `s_%${ref.slice(2)}`);
    if (rows.length > 1)
      throw new CaptainError('ambiguous_id', `${ref} matches more than one source`);
    const [row] = rows;
    if (row !== undefined) return sourceFromRow(row);
  }
  throw new CaptainError('not_found', `no source ${ref}`, 'capi source list shows them');
}

export function allSources(db: Db): Source[] {
  return db.prepare(`${SOURCE_SELECT} ORDER BY name`).all().map(sourceFromRow);
}

export function allWatches(db: Db, taskId?: string): Watch[] {
  const rows =
    taskId === undefined
      ? db.prepare(`${WATCH_SELECT} ORDER BY id`).all()
      : db.prepare(`${WATCH_SELECT} WHERE task_id = ? ORDER BY id`).all(taskId);
  return rows.map(watchFromRow);
}

export function loadWatch(db: Db, id: string): Watch {
  const row: unknown = db.prepare(`${WATCH_SELECT} WHERE id = ?`).get(id);
  if (row === undefined) throw new CaptainError('not_found', `no subscription ${id}`);
  return watchFromRow(row);
}

export interface ItemState {
  snapshot: unknown;
  version: string | null;
  seenKeys: string[];
  polledAt: string;
}

const strings = (v: unknown): string[] =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];

export function itemStates(db: Db, sourceId: string): Map<string, ItemState> {
  const out = new Map<string, ItemState>();
  for (const raw of db
    .prepare(
      'SELECT item_key, snapshot, version, seen_keys, polled_at FROM watch_state WHERE source_id = ?',
    )
    .all(sourceId)) {
    const r = asRecord(raw);
    out.set(String(r['item_key']), {
      snapshot: json(r['snapshot']),
      version: typeof r['version'] === 'string' ? r['version'] : null,
      seenKeys: strings(json(r['seen_keys'])),
      polledAt: String(r['polled_at']),
    });
  }
  return out;
}
