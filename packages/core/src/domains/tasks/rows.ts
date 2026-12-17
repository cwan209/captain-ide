import { CaptainError, TaskSchema, type Task, type TaskDep, type TaskId } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { fromRow, insertRow, toColumns, updateRow } from '../../sql.ts';

export const TASK_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'parent_id',
  'ord',
  'title',
  'brief',
  'acceptance',
  'phase',
  'archived_at',
  'intent',
  'model',
  'effort',
  'size',
  'leader_run_id',
  'picked_run_id',
  'repo',
  'is_option',
  'no_repo',
  'version',
  'created_at',
  'updated_at',
]);

const SELECT = `SELECT ${[...TASK_COLUMNS].join(', ')} FROM tasks`;

export const taskFromRow = (row: unknown): Task => TaskSchema.parse(fromRow(row));

export function findTask(db: Db, id: string): Task | null {
  const row: unknown = db.prepare(`${SELECT} WHERE id = ?`).get(id);
  return row === undefined ? null : taskFromRow(row);
}

export function loadTask(db: Db, id: string): Task {
  const t = findTask(db, id);
  if (t === null) throw new CaptainError('not_found', `no task ${id}`);
  return t;
}

export function allTasks(db: Db): Task[] {
  return db.prepare(`${SELECT} ORDER BY parent_id, ord, id`).all().map(taskFromRow);
}

export function childrenOf(db: Db, parentId: TaskId | null): Task[] {
  return db
    .prepare(`${SELECT} WHERE parent_id IS ? ORDER BY ord, id`)
    .all(parentId)
    .map(taskFromRow);
}

export function insertTask(db: Db, task: Task): void {
  insertRow(db, 'tasks', toColumns(task, TASK_COLUMNS));
}

export function writeTask(db: Db, id: string, patch: Partial<Task>): void {
  updateRow(db, 'tasks', id, toColumns(patch, TASK_COLUMNS));
}

/** The task and all its descendants, root first. */
export function subtreeIds(db: Db, rootId: string): TaskId[] {
  return db
    .prepare(
      `WITH RECURSIVE sub(id, depth) AS (
         SELECT id, 0 FROM tasks WHERE id = ?
         UNION ALL SELECT t.id, sub.depth + 1 FROM tasks t JOIN sub ON t.parent_id = sub.id
       ) SELECT id FROM sub ORDER BY depth`,
    )
    .pluck()
    .all(rootId)
    .map((id) => TaskSchema.shape.id.parse(id));
}

export function allDeps(db: Db): TaskDep[] {
  return db
    .prepare('SELECT blocker_id, blocked_id FROM task_deps ORDER BY blocker_id, blocked_id')
    .all()
    .map((r) => {
      const o = fromRow(r);
      return {
        blockerId: TaskSchema.shape.id.parse(o['blockerId']),
        blockedId: TaskSchema.shape.id.parse(o['blockedId']),
      };
    });
}

/** Levels above a task: 0 for a top-level task (the tree-depth limit, §10.4). */
export function depthOf(db: Db, id: string): number {
  const v: unknown = db
    .prepare(
      `WITH RECURSIVE up(id, parent_id, n) AS (
         SELECT id, parent_id, 0 FROM tasks WHERE id = ?
         UNION ALL SELECT t.id, t.parent_id, up.n + 1 FROM tasks t JOIN up ON t.id = up.parent_id
       ) SELECT max(n) FROM up`,
    )
    .pluck()
    .get(id);
  if (typeof v !== 'number') throw new CaptainError('not_found', `no task ${id}`);
  return v;
}
