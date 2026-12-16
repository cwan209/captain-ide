import { VerdictSchema, type Verdict, type VerdictResult } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord, resolveId } from '../../sql.ts';
import { command } from '../../tx.ts';

export interface RecordVerdictParams {
  taskId: string;
  runId: string | null;
  verifierRunId: string | null;
  stage: Verdict['stage'];
  result: VerdictResult;
  passed?: number | undefined;
  total?: number | undefined;
  summary: string;
}

export const VERDICT_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'task_id',
  'run_id',
  'verifier_run_id',
  'stage',
  'result',
  'passed',
  'total',
  'summary',
  'created_at',
]);

/** Store a verdict and announce it on its task (§5.3). Who may judge is checked by the caller. */
export const record = command(
  'verdict.record',
  (tx, p: RecordVerdictParams): { verdict: Verdict } => {
    const verdict = VerdictSchema.parse({
      id: tx.newId('verdict'),
      taskId: resolveId(tx.db, 'task', p.taskId),
      runId: p.runId,
      verifierRunId: p.verifierRunId,
      stage: p.stage,
      result: p.result,
      passed: p.passed ?? null,
      total: p.total ?? null,
      summary: p.summary,
      createdAt: tx.ctx.now,
    });
    tx.db
      .prepare(
        `INSERT INTO verdicts (id, task_id, run_id, verifier_run_id, stage, result, passed, total, summary, created_at)
         VALUES (@id, @taskId, @runId, @verifierRunId, @stage, @result, @passed, @total, @summary, @createdAt)`,
      )
      .run(verdict);
    tx.emit({
      type: 'task.verdict_recorded',
      entity: 'task',
      entityId: verdict.taskId,
      payload: { verdict },
    });
    return { verdict };
  },
);

export function list(db: Db, taskRef: string): Verdict[] {
  const taskId = resolveId(db, 'task', taskRef);
  return db
    .prepare('SELECT * FROM verdicts WHERE task_id = ? ORDER BY created_at DESC, id DESC')
    .all(taskId)
    .map((raw) => {
      const r = asRecord(raw);
      return VerdictSchema.parse({
        id: r['id'],
        taskId: r['task_id'],
        runId: r['run_id'],
        verifierRunId: r['verifier_run_id'],
        stage: r['stage'],
        result: r['result'],
        passed: r['passed'],
        total: r['total'],
        summary: r['summary'],
        createdAt: r['created_at'],
      });
    });
}
