import { CaptainError, ID_PREFIXES, IdRefSchema, shortId, type IdKind } from '@captain/protocol';
import type { Db } from './db/types.ts';

export type SqlValue = string | number | bigint | null;

/** Columns stored as INTEGER 0/1 but exposed as booleans. */
const BOOL_COLUMNS = new Set([
  'taken_over',
  'cost_is_estimate',
  'enabled',
  'paused',
  'rotate',
  'is_option',
  'no_repo',
]);

const snake = (key: string) => key.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`);
const camel = (col: string) => col.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase());

export function asRecord(row: unknown): Record<string, unknown> {
  if (typeof row !== 'object' || row === null) throw new Error('expected a row object');
  return row as Record<string, unknown>;
}

/** DB row → camelCase object with booleans restored. Callers parse the result with a schema. */
export function fromRow(row: unknown): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [col, v] of Object.entries(asRecord(row))) {
    out[camel(col)] = BOOL_COLUMNS.has(col) ? v === 1 : v;
  }
  return out;
}

/** camelCase object → column map. Only keys in `allowed` pass: column names are spliced into SQL. */
export function toColumns(obj: object, allowed: ReadonlySet<string>): Record<string, SqlValue> {
  const out: Record<string, SqlValue> = {};
  for (const [key, v] of Object.entries(obj)) {
    if (v === undefined) continue;
    const col = snake(key);
    if (!allowed.has(col)) throw new Error(`unknown column ${col}`);
    out[col] = toSql(v);
  }
  return out;
}

function toSql(v: unknown): SqlValue {
  if (v === null || typeof v === 'string' || typeof v === 'number' || typeof v === 'bigint') {
    return v;
  }
  if (typeof v === 'boolean') return v ? 1 : 0;
  throw new Error(`cannot store ${typeof v} in a column`);
}

export function insertRow(db: Db, table: string, cols: Record<string, SqlValue>): void {
  const names = Object.keys(cols);
  db.prepare(
    `INSERT INTO ${table} (${names.join(', ')}) VALUES (${names.map((n) => `@${n}`).join(', ')})`,
  ).run(cols);
}

export function updateRow(db: Db, table: string, id: string, cols: Record<string, SqlValue>): void {
  const names = Object.keys(cols);
  if (names.length === 0) return;
  const res = db
    .prepare(`UPDATE ${table} SET ${names.map((n) => `${n} = @${n}`).join(', ')} WHERE id = @__id`)
    .run({ ...cols, __id: id });
  if (res.changes !== 1) throw new Error(`${table} ${id}: expected one row updated`);
}

/** Drop undefined keys, so a spread patch cannot erase a field the caller did not mention. */
export function definedOnly<T extends object>(o: T): { [K in keyof T]?: Exclude<T[K], undefined> } {
  const out: { [K in keyof T]?: Exclude<T[K], undefined> } = {};
  for (const k of Object.keys(o) as (keyof T)[]) {
    const v = o[k];
    if (v !== undefined) out[k] = v as Exclude<T[typeof k], undefined>;
  }
  return out;
}

/** Which fields differ, as `{ before, after }` restricted to those fields. */
export function diff<T extends object>(
  before: T,
  after: T,
): { before: Partial<T>; after: Partial<T> } | null {
  const b: Partial<T> = {};
  const a: Partial<T> = {};
  let changed = false;
  for (const key of Object.keys(after) as (keyof T)[]) {
    if (before[key] !== after[key]) {
      b[key] = before[key];
      a[key] = after[key];
      changed = true;
    }
  }
  return changed ? { before: b, after: a } : null;
}

const TABLE_OF: Partial<Record<IdKind, string>> = {
  task: 'tasks',
  run: 'runs',
  ask: 'asks',
  source: 'sources',
  subscription: 'subscriptions',
  commentThread: 'comment_threads',
};

/**
 * Resolve what a user or agent typed (full id, unique prefix or unique tail of the hex part) to a
 * full id. Short ids are tails (ids.ts explains why), so both directions are accepted.
 */
export function resolveId(db: Db, kind: IdKind, ref: string): string {
  const table = TABLE_OF[kind];
  if (table === undefined) throw new Error(`no table for ${kind} ids`);
  const parsed = IdRefSchema.safeParse(ref);
  const prefix = ID_PREFIXES[kind];
  if (!parsed.success || !ref.startsWith(`${prefix}_`)) {
    throw new CaptainError('validation', `"${ref}" is not a ${kind} id`, `expected ${prefix}_…`);
  }
  const frag = ref.slice(prefix.length + 1);
  // Hex only (checked above), so LIKE needs no escaping.
  const rows = db
    .prepare(`SELECT id FROM ${table} WHERE id LIKE ? OR id LIKE ? LIMIT 6`)
    .pluck()
    .all(`${prefix}_${frag}%`, `${prefix}_%${frag}`);
  const ids = rows.filter((r): r is string => typeof r === 'string');
  const [first] = ids;
  if (first === undefined) throw new CaptainError('not_found', `no ${kind} matches ${ref}`);
  if (ids.length > 1) {
    throw new CaptainError(
      'ambiguous_id',
      `${ref} matches more than one ${kind}`,
      'type more digits',
      { candidates: ids.map(shortId) },
    );
  }
  return first;
}
