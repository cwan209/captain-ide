import { createHash, randomUUID } from 'node:crypto';
import {
  CaptainError,
  newId as defaultNewId,
  type Actor,
  type EntityKind,
  type Event,
  type EventType,
  type IdKind,
  type Timestamp,
} from '@captain/protocol';
import type { Db } from './db/types.ts';
import { asRecord } from './sql.ts';

/** Per-call context. `now` comes from the caller so tests and replays control the clock. */
export interface Ctx {
  actor: Actor;
  now: Timestamp;
  dryRun?: boolean;
  idempotencyKey?: string;
}

export interface EventInput {
  type: EventType;
  entity: EntityKind;
  entityId: string;
  payload: Record<string, unknown>;
}

export type NewId = (kind: IdKind) => string;

export interface CoreEnv {
  db: Db;
  newId: NewId;
  newCmdId: () => string;
}

/** What a command body gets: the open transaction, the caller, and the way to record events. */
export interface Tx {
  db: Db;
  ctx: Ctx;
  newId: NewId;
  emit(e: EventInput): Event;
}

export type CommandFn<P, R> = (tx: Tx, params: P) => R;

export interface CommandOutput<R> {
  result: R;
  /** Events written (or, for a dry run, that would have been written). Empty on an idempotent replay. */
  events: Event[];
  /** true when the idempotency key matched an earlier call and its stored result was returned. */
  replayed: boolean;
}

export type Command<P, R> = (env: CoreEnv, ctx: Ctx, params: P) => CommandOutput<R>;

export function defaultEnv(db: Db): CoreEnv {
  return { db, newId: defaultNewId, newCmdId: randomUUID };
}

class DryRunRollback<R> extends Error {
  readonly output: CommandOutput<R>;
  constructor(output: CommandOutput<R>) {
    super('dry run');
    this.output = output;
  }
}

/**
 * The only write path (§4.6): one synchronous transaction holds the state change, its events and
 * the idempotency record, so a client can never see one without the others.
 *
 * - idempotency hit → the stored result, nothing written; same key with other params → conflict;
 * - dry run → the body runs for real and is rolled back, so the result and events are exact.
 */
export function command<P, R>(name: string, fn: CommandFn<P, R>): Command<P, R> {
  return (env, ctx, params) => {
    const { db } = env;
    const key = ctx.idempotencyKey;
    const paramsHash = key === undefined ? '' : hashParams(name, params);

    const run = (): CommandOutput<R> => {
      if (key !== undefined && ctx.dryRun !== true) {
        const hit = lookupIdempotency(db, ctx.actor, key, name, paramsHash);
        // Our own JSON, stored by this same command, so it has the command's result type.
        if (hit !== null) return { result: hit.value as R, events: [], replayed: true };
      }
      const cmdId = env.newCmdId();
      const events: Event[] = [];
      const tx: Tx = {
        db,
        ctx,
        newId: env.newId,
        emit: (e) => {
          const ev = appendEvent(db, ctx, cmdId, e);
          events.push(ev);
          return ev;
        },
      };
      const result = fn(tx, params);
      const output = { result, events, replayed: false };
      if (ctx.dryRun === true) throw new DryRunRollback(output);
      if (key !== undefined) {
        db.prepare(
          'INSERT INTO idempotency (actor, key, method, params_hash, result, ts) VALUES (?, ?, ?, ?, ?, ?)',
        ).run(ctx.actor, key, name, paramsHash, JSON.stringify(result), ctx.now);
      }
      return output;
    };

    try {
      return db.transaction(run)();
    } catch (err) {
      if (err instanceof DryRunRollback) return (err as DryRunRollback<R>).output;
      throw err;
    }
  };
}

function appendEvent(db: Db, ctx: Ctx, cmdId: string, e: EventInput): Event {
  const seq: unknown = db
    .prepare(
      'INSERT INTO events (ts, actor, type, entity, entity_id, payload, cmd_id) VALUES (?, ?, ?, ?, ?, ?, ?) RETURNING seq',
    )
    .pluck()
    .get(ctx.now, ctx.actor, e.type, e.entity, e.entityId, JSON.stringify(e.payload), cmdId);
  if (typeof seq !== 'number') throw new Error('events insert returned no seq');
  return {
    seq,
    ts: ctx.now,
    actor: ctx.actor,
    type: e.type,
    entity: e.entity,
    entityId: e.entityId,
    // Round-trip so the returned payload is exactly what a reader of the log will get.
    payload: parsePayload(JSON.stringify(e.payload)),
    cmdId,
  };
}

export function parsePayload(text: string): Record<string, unknown> {
  const v: unknown = JSON.parse(text);
  if (typeof v !== 'object' || v === null || Array.isArray(v)) {
    throw new Error('event payload is not an object');
  }
  return v as Record<string, unknown>;
}

function lookupIdempotency(
  db: Db,
  actor: Actor,
  key: string,
  method: string,
  paramsHash: string,
): { value: unknown } | null {
  const raw: unknown = db
    .prepare('SELECT method, params_hash, result FROM idempotency WHERE actor = ? AND key = ?')
    .get(actor, key);
  if (raw === undefined) return null;
  const row = asRecord(raw);
  if (row['method'] !== method || row['params_hash'] !== paramsHash) {
    throw new CaptainError(
      'conflict',
      `idempotency key "${key}" was already used for a different call`,
      'use a new key for a new request',
      { method: row['method'] },
    );
  }
  if (typeof row['result'] !== 'string') throw new Error('idempotency result is not text');
  return { value: JSON.parse(row['result']) };
}

function hashParams(method: string, params: unknown): string {
  return createHash('sha256')
    .update(method)
    .update('\0')
    .update(stableStringify(params))
    .digest('hex');
}

/** JSON with sorted keys, so `{a, b}` and `{b, a}` hash the same. */
export function stableStringify(v: unknown): string {
  if (Array.isArray(v)) return `[${v.map(stableStringify).join(',')}]`;
  if (typeof v === 'object' && v !== null) {
    const entries = Object.entries(v)
      .filter(([, x]) => x !== undefined)
      .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
    return `{${entries.map(([k, x]) => `${JSON.stringify(k)}:${stableStringify(x)}`).join(',')}}`;
  }
  return v === undefined ? 'null' : JSON.stringify(v);
}
