import { CaptainError, type ParsedParamsOf, type ResultOf, type Run } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { selectRuns, toWire } from '../runs/rows.ts';
import { captainMessageFromRow, CAPTAIN_MESSAGE_SELECT } from './rows.ts';

/**
 * The latest page, oldest first, as a chat reads. `nextCursor` points at older messages. Ids are
 * UUIDv7, so id order is creation order.
 */
export function history(db: Db, p: ParsedParamsOf<'captain.history'>): ResultOf<'captain.history'> {
  const args: unknown[] = [];
  let where = '';
  if (p.cursor !== undefined) {
    if (!/^m_[0-9a-f]{32}$/.test(p.cursor)) throw new CaptainError('validation', 'bad cursor');
    where = 'WHERE id < ?';
    args.push(p.cursor);
  }
  const limit = p.limit ?? 200;
  const rows = db
    .prepare(`${CAPTAIN_MESSAGE_SELECT} ${where} ORDER BY id DESC LIMIT ?`)
    .all(...args, limit + 1)
    .map(captainMessageFromRow);
  const page = rows.slice(0, limit);
  return {
    items: page.reverse(),
    nextCursor: rows.length > limit ? (page[0]?.id ?? null) : null,
  };
}

/** The newest Captain run, live or not: the one to resume after a restart. */
export function latestRun(db: Db): Run | null {
  const [run] = selectRuns(db, "WHERE role = 'captain' ORDER BY id DESC LIMIT 1", []);
  return run === undefined ? null : toWire(run);
}
