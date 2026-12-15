import { CaptainError, type Ask, type ParsedParamsOf, type ResultOf } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
import { askFromRow, ASK_SELECT, loadAsk } from './rows.ts';

export function get(db: Db, ref: string): ResultOf<'ask.answer'> {
  return { ask: loadAsk(db, resolveId(db, 'ask', ref)) };
}

/** Newest first; the cursor is the last id of the previous page. */
export function list(db: Db, p: ParsedParamsOf<'ask.list'>): ResultOf<'ask.list'> {
  const where: string[] = [];
  const args: unknown[] = [];
  if (p.state !== undefined) {
    where.push('state = ?');
    args.push(p.state);
  }
  if (p.routeTo !== undefined) {
    where.push('route_to = ?');
    args.push(p.routeTo);
  }
  if (p.taskId !== undefined) {
    where.push('task_id = ?');
    args.push(resolveId(db, 'task', p.taskId));
  }
  if (p.cursor !== undefined) {
    if (!/^a_[0-9a-f]{32}$/.test(p.cursor)) throw new CaptainError('validation', 'bad cursor');
    where.push('id < ?');
    args.push(p.cursor);
  }
  const limit = p.limit ?? 50;
  const rows = db
    .prepare(
      `${ASK_SELECT} ${where.length > 0 ? `WHERE ${where.join(' AND ')}` : ''} ORDER BY id DESC LIMIT ?`,
    )
    .all(...args, limit + 1)
    .map(askFromRow);
  const page = rows.slice(0, limit);
  return { items: page, nextCursor: rows.length > limit ? (page.at(-1)?.id ?? null) : null };
}

/** The open permission ask standing for one agent request, if any (the hook waits on it). */
export function openPermission(db: Db, p: { runId: string; requestId: string }): Ask | null {
  const row: unknown = db
    .prepare(
      `${ASK_SELECT} WHERE run_id = ? AND request_id = ? AND kind = 'permission' AND state = 'open' ORDER BY id DESC LIMIT 1`,
    )
    .get(p.runId, p.requestId);
  return row === undefined ? null : askFromRow(row);
}

/** Open permission asks of a run, oldest first, with the request each stands for. */
export function openPermissionsOfRun(
  db: Db,
  runId: string,
): { ask: Ask; requestId: string | null }[] {
  return db
    .prepare(
      `${ASK_SELECT} WHERE run_id = ? AND kind = 'permission' AND state = 'open' ORDER BY id`,
    )
    .all(runId)
    .map((row) => ({
      ask: askFromRow(row),
      requestId: (row as { request_id: string | null }).request_id,
    }));
}
