import { command } from '../../tx.ts';
import { loadJob, type CleanupItem, type CleanupJob } from './rows.ts';

/**
 * The daemon reports progress on a cleanup job (§5.9 step 3): it deletes files after the delete
 * committed, possibly across a restart, so each item is marked as it goes. Bookkeeping, not history:
 * no event, and replay does not rebuild cleanup jobs.
 */
export const report = command(
  'cleanup.report',
  (
    tx,
    p: { id: string; results: readonly { target: string; error?: string | undefined }[] },
  ): { job: CleanupJob } => {
    const job = loadJob(tx.db, p.id);
    const byTarget = new Map(p.results.map((r) => [r.target, r.error]));
    const items: CleanupItem[] = job.items.map((it) => {
      if (!byTarget.has(it.target)) return it;
      const error = byTarget.get(it.target);
      return error === undefined
        ? { kind: it.kind, target: it.target, done: true }
        : { ...it, done: false, error };
    });
    // Files, worktrees and branches are removed by different daemon domains, one report each:
    // the job needs attention only once every unfinished item has failed.
    const open = items.filter((i) => !i.done);
    const state =
      open.length === 0
        ? 'done'
        : open.every((i) => i.error !== undefined)
          ? 'needs_attention'
          : 'pending';
    tx.db
      .prepare('UPDATE cleanup_jobs SET items = ?, state = ? WHERE id = ?')
      .run(JSON.stringify(items), state, job.id);
    return { job: { ...job, items, state } };
  },
);
