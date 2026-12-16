import type { TaskId } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord } from '../../sql.ts';

/** A task's worktree (issue #58). `removedAt` set: gone from disk, branch kept for a later run. */
export interface WorktreeRecord {
  taskId: TaskId;
  repo: string;
  path: string;
  branch: string;
  baseSha: string;
  createdAt: string;
  removedAt: string | null;
  /** The merge commit this task's branch made on its parent's branch (§19.3), once merged. */
  mergedSha: string | null;
}

/** A commit found on a task's branch, and the run whose worktree it was found in. */
export interface TaskCommit {
  taskId: TaskId;
  sha: string;
  runId: string | null;
  createdAt: string;
}

const SELECT =
  'SELECT task_id, repo, path, branch, base_sha, created_at, removed_at, merged_sha FROM worktrees';

function str(o: Record<string, unknown>, k: string): string {
  const v = o[k];
  if (typeof v !== 'string') throw new Error(`worktrees.${k} is not text`);
  return v;
}

function fromRow(row: unknown): WorktreeRecord {
  const o = asRecord(row);
  const removed = o['removed_at'];
  return {
    taskId: str(o, 'task_id') as TaskId,
    repo: str(o, 'repo'),
    path: str(o, 'path'),
    branch: str(o, 'branch'),
    baseSha: str(o, 'base_sha'),
    createdAt: str(o, 'created_at'),
    removedAt: typeof removed === 'string' ? removed : null,
    mergedSha: typeof o['merged_sha'] === 'string' ? o['merged_sha'] : null,
  };
}

export function findWorktree(db: Db, taskId: string): WorktreeRecord | null {
  const row: unknown = db.prepare(`${SELECT} WHERE task_id = ?`).get(taskId);
  return row === undefined ? null : fromRow(row);
}

/** Worktrees of these tasks, removed ones included (their branches still exist). */
export function worktreesOf(db: Db, taskIds: readonly string[]): WorktreeRecord[] {
  return db
    .prepare(`${SELECT} WHERE task_id IN (SELECT value FROM json_each(?)) ORDER BY task_id`)
    .all(JSON.stringify(taskIds))
    .map(fromRow);
}

export function allWorktrees(db: Db): WorktreeRecord[] {
  return db.prepare(`${SELECT} ORDER BY task_id`).all().map(fromRow);
}

/** A task's commits, oldest first. */
export function commitsOf(db: Db, taskId: string): TaskCommit[] {
  return db
    .prepare(
      'SELECT task_id, sha, run_id, created_at FROM task_commits WHERE task_id = ? ORDER BY created_at, rowid',
    )
    .all(taskId)
    .map((row) => {
      const o = asRecord(row);
      const run = o['run_id'];
      return {
        taskId: str(o, 'task_id') as TaskId,
        sha: str(o, 'sha'),
        runId: typeof run === 'string' ? run : null,
        createdAt: str(o, 'created_at'),
      };
    });
}
