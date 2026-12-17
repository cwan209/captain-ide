import { PlanSchema, type Plan } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord } from '../../sql.ts';

export const PLAN_COLUMNS: ReadonlySet<string> = new Set([
  'task_id',
  'prose',
  'version',
  'updated_at',
]);

/**
 * A task's plan prose, with when its plan was approved: taken from the event that turned the task
 * approved (plan.approve), so approval keeps one record instead of two that could disagree.
 */
export function findPlan(db: Db, taskId: string): Plan | null {
  const raw: unknown = db.prepare('SELECT prose, version FROM plans WHERE task_id = ?').get(taskId);
  if (raw === undefined) return null;
  const r = asRecord(raw);
  const ev: unknown = db
    .prepare(
      `SELECT ts, actor FROM events
       WHERE entity = 'task' AND entity_id = ? AND type = 'task.updated'
         AND json_extract(payload, '$.after.phase') = 'approved'
       ORDER BY seq DESC LIMIT 1`,
    )
    .get(taskId);
  const e = ev === undefined ? null : asRecord(ev);
  return PlanSchema.parse({
    rootTaskId: taskId,
    prose: r['prose'],
    version: r['version'],
    approvedAt: e?.['ts'] ?? null,
    approvedBy: e?.['actor'] ?? null,
  });
}
