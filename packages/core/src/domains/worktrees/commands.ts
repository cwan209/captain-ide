import { CaptainError } from '@captain/protocol';
import { loadTask } from '../tasks/rows.ts';
import { command } from '../../tx.ts';
import { findWorktree, type WorktreeRecord } from './rows.ts';

/**
 * The daemon made (or re-made) a task's worktree. Re-making after an archive keeps the branch and
 * its base, so only the path and the removal mark change.
 */
export const record = command(
  'worktree.record',
  (
    tx,
    p: { taskId: string; repo: string; path: string; branch: string; baseSha: string },
  ): { worktree: WorktreeRecord } => {
    const task = loadTask(tx.db, p.taskId);
    const prev = findWorktree(tx.db, task.id);
    if (prev === null) {
      tx.db
        .prepare(
          `INSERT INTO worktrees (task_id, repo, path, branch, base_sha, created_at, removed_at)
           VALUES (?, ?, ?, ?, ?, ?, NULL)`,
        )
        .run(task.id, p.repo, p.path, p.branch, p.baseSha, tx.ctx.now);
    } else {
      if (prev.branch !== p.branch) {
        throw new CaptainError(
          'conflict',
          `task ${task.id} already has branch ${prev.branch}, not ${p.branch}`,
        );
      }
      tx.db
        .prepare('UPDATE worktrees SET repo = ?, path = ?, removed_at = NULL WHERE task_id = ?')
        .run(p.repo, p.path, task.id);
    }
    const wt = findWorktree(tx.db, task.id);
    if (wt === null) throw new Error('worktree row vanished');
    return { worktree: wt };
  },
);

/** The worktree directory is gone (archive); the row stays so the branch and base are known. */
export const markRemoved = command(
  'worktree.removed',
  (tx, p: { taskId: string }): { removed: boolean } => {
    const res = tx.db
      .prepare('UPDATE worktrees SET removed_at = ? WHERE task_id = ? AND removed_at IS NULL')
      .run(tx.ctx.now, p.taskId);
    return { removed: res.changes === 1 };
  },
);

/** A finished subtask's branch was merged into its parent's branch (§19.3). */
export const markMerged = command(
  'worktree.merged',
  (tx, p: { taskId: string; mergedSha: string }): { merged: boolean } => {
    const res = tx.db
      .prepare('UPDATE worktrees SET merged_sha = ? WHERE task_id = ?')
      .run(p.mergedSha, p.taskId);
    return { merged: res.changes === 1 };
  },
);

/** Commits found on a task's branch; ones already known are kept as first recorded. */
export const recordCommits = command(
  'task.commits_scanned',
  (tx, p: { taskId: string; runId: string | null; shas: readonly string[] }): { added: number } => {
    const task = loadTask(tx.db, p.taskId);
    const insert = tx.db.prepare(
      'INSERT OR IGNORE INTO task_commits (task_id, sha, run_id, created_at) VALUES (?, ?, ?, ?)',
    );
    let added = 0;
    for (const sha of p.shas) added += insert.run(task.id, sha, p.runId, tx.ctx.now).changes;
    return { added };
  },
);
