import { CaptainError, type CommentThread, type CommentThreadState } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
import { subtreeIds } from '../tasks/rows.ts';
import { findThreadRow, threadOf, threadRows } from './rows.ts';

export interface ListParams {
  rootId?: string | undefined;
  taskId?: string | undefined;
  state?: CommentThreadState | undefined;
}

/**
 * A tree's threads: those on tasks under the root now, plus those made in this tree whose task was
 * since deleted or moved away (orphans stay where people last saw them). Oldest first.
 */
export function list(db: Db, p: ListParams): CommentThread[] {
  if ((p.rootId === undefined) === (p.taskId === undefined)) {
    throw new CaptainError('validation', 'comment.list: give rootId or taskId');
  }
  let rows;
  if (p.taskId !== undefined) {
    rows = threadRows(db, 'task_id = @t', { t: resolveId(db, 'task', p.taskId) });
  } else {
    const root = resolveId(db, 'task', p.rootId ?? '');
    rows = threadRows(db, 'root_id = @r OR task_id IN (SELECT value FROM json_each(@ids))', {
      r: root,
      ids: JSON.stringify(subtreeIds(db, root)),
    });
  }
  const threads = rows.map((r) => threadOf(db, r));
  return p.state === undefined ? threads : threads.filter((t) => t.state === p.state);
}

export function get(db: Db, id: string): CommentThread | null {
  const row = findThreadRow(db, id);
  return row === null ? null : threadOf(db, row);
}
