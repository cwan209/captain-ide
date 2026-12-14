import {
  ActorSchema,
  CaptainError,
  EventSchema,
  kindOf,
  type Actor,
  type EntityKind,
  type Event,
  type ParsedParamsOf,
  type ResultOf,
} from '@captain/protocol';
import type { Db } from '../db/types.ts';
import { asRecord, resolveId } from '../sql.ts';
import { parsePayload } from '../tx.ts';

export interface ReadEventsParams {
  /** Exclusive: events with seq > since. */
  since?: number;
  limit?: number;
  actor?: Actor;
  entity?: EntityKind;
  entityId?: string;
}

export function eventFromRow(raw: unknown): Event {
  const r = asRecord(raw);
  const payload = r['payload'];
  if (typeof payload !== 'string') throw new Error('events.payload is not text');
  return EventSchema.parse({
    seq: r['seq'],
    ts: r['ts'],
    actor: ActorSchema.parse(r['actor']),
    type: r['type'],
    entity: r['entity'],
    entityId: r['entity_id'],
    payload: parsePayload(payload),
    cmdId: r['cmd_id'],
  });
}

/** Oldest first. A client resumes by passing the last seq it saw. */
export function readEvents(db: Db, p: ReadEventsParams = {}): Event[] {
  const where = ['seq > @since'];
  if (p.actor !== undefined) where.push('actor = @actor');
  if (p.entity !== undefined) where.push('entity = @entity');
  if (p.entityId !== undefined) where.push('entity_id = @entityId');
  return db
    .prepare(
      `SELECT seq, ts, actor, type, entity, entity_id, payload, cmd_id FROM events
       WHERE ${where.join(' AND ')} ORDER BY seq LIMIT @limit`,
    )
    .all({
      since: p.since ?? 0,
      limit: p.limit ?? 1000,
      actor: p.actor ?? null,
      entity: p.entity ?? null,
      entityId: p.entityId ?? null,
    })
    .map(eventFromRow);
}

export function lastSeq(db: Db): number {
  const v: unknown = db.prepare('SELECT coalesce(max(seq), 0) FROM events').pluck().get();
  return typeof v === 'number' ? v : 0;
}

/** `events.tail`. An entityId fragment is resolved through its prefix (t_, r_, a_). */
export function tail(db: Db, p: ParsedParamsOf<'events.tail'>): ResultOf<'events.tail'> {
  const since = p.since ?? 0;
  let entityId: string | undefined;
  if (p.entityId !== undefined) {
    const kind = kindOf(p.entityId);
    if (kind === null) throw new CaptainError('validation', `unknown id kind: ${p.entityId}`);
    entityId = resolveId(db, kind, p.entityId);
  }
  const events = readEvents(db, {
    since,
    limit: p.limit ?? 200,
    ...(p.actor === undefined ? {} : { actor: p.actor }),
    ...(p.entity === undefined ? {} : { entity: p.entity }),
    ...(entityId === undefined ? {} : { entityId }),
  });
  return { events, nextSince: events.at(-1)?.seq ?? since };
}
