import { CaptainError, type Plan } from '@captain/protocol';
import { resolveId } from '../../sql.ts';
import { command } from '../../tx.ts';
import { loadTask } from '../tasks/rows.ts';
import { findPlan } from './rows.ts';

/**
 * Write a task's plan prose (CAS on the plan's own version, 0 before the first write). The task
 * half of PLAN.md is the tree, so this never touches tasks.
 */
export const setProse = command(
  'plan.setProse',
  (tx, p: { id: string; prose: string; expectVersion: number }): { plan: Plan } => {
    const { db, ctx } = tx;
    const task = loadTask(db, resolveId(db, 'task', p.id));
    const current = findPlan(db, task.id);
    const version = current?.version ?? 0;
    if (version !== p.expectVersion) {
      throw new CaptainError(
        'conflict',
        `plan of ${task.id} is at version ${String(version)}, not ${String(p.expectVersion)}`,
        'read it again (capi plan show --json) and retry',
        { currentVersion: version },
      );
    }
    const next = version + 1;
    db.prepare(
      `INSERT INTO plans (task_id, prose, version, updated_at) VALUES (@id, @prose, @v, @now)
       ON CONFLICT(task_id) DO UPDATE SET prose = excluded.prose, version = excluded.version,
         updated_at = excluded.updated_at`,
    ).run({ id: task.id, prose: p.prose, v: next, now: ctx.now });
    const plan = findPlan(db, task.id);
    if (plan === null) throw new Error('plan vanished in its own transaction');
    tx.emit({
      type: 'plan.prose_set',
      entity: 'task',
      entityId: task.id,
      payload: { prose: p.prose, version: next, updatedAt: ctx.now },
    });
    return { plan };
  },
);
