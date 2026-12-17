import { AskSchema, CaptainError, type Ask } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { fromRow, insertRow, toColumns, updateRow } from '../../sql.ts';

export const ASK_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'task_id',
  'run_id',
  'kind',
  'route_to',
  'author',
  'body',
  'answer',
  'decision_wiki_id',
  'state',
  'created_at',
  'answered_at',
  'request_id',
  'closed_by',
  'close_reason',
]);

export const ASK_SELECT = `SELECT ${[...ASK_COLUMNS].join(', ')} FROM asks`;

export const askFromRow = (row: unknown): Ask => AskSchema.parse(fromRow(row));

export function loadAsk(db: Db, id: string): Ask {
  const row: unknown = db.prepare(`${ASK_SELECT} WHERE id = ?`).get(id);
  if (row === undefined) throw new CaptainError('not_found', `no ask ${id}`);
  return askFromRow(row);
}

export function insertAsk(db: Db, ask: Ask, requestId?: string): void {
  insertRow(db, 'asks', toColumns({ ...ask, requestId }, ASK_COLUMNS));
}

export function writeAsk(db: Db, id: string, patch: Partial<Ask>): void {
  updateRow(db, 'asks', id, toColumns(patch, ASK_COLUMNS));
}
