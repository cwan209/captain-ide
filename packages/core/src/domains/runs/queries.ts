import {
  CaptainError,
  type CostSum,
  isLive,
  RoleSchema,
  RunStateSchema,
  type ParsedParamsOf,
  type ResultOf,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { asRecord, resolveId } from '../../sql.ts';
import { loadRun, selectRuns, toWire, type RunRecord } from './rows.ts';

export function get(db: Db, p: ParsedParamsOf<'run.get'>): ResultOf<'run.get'> {
  return { run: toWire(loadRun(db, resolveId(db, 'run', p.id))) };
}

/** Newest first; the cursor is the last id of the previous page (ids sort by creation time). */
export function list(db: Db, p: ParsedParamsOf<'run.list'>): ResultOf<'run.list'> {
  const where: string[] = [];
  const args: unknown[] = [];
  if (p.taskId !== undefined) {
    where.push('task_id = ?');
    args.push(resolveId(db, 'task', p.taskId));
  }
  const states = p.live === true ? RunStateSchema.options.filter(isLive) : p.states;
  if (states !== undefined) {
    where.push(`state IN (${states.map(() => '?').join(', ') || 'NULL'})`);
    args.push(...states);
  }
  if (p.cursor !== undefined) {
    if (!/^r_[0-9a-f]{32}$/.test(p.cursor)) throw new CaptainError('validation', 'bad cursor');
    where.push('id < ?');
    args.push(p.cursor);
  }
  const limit = p.limit ?? 50;
  const rows = selectRuns(
    db,
    `${where.length > 0 ? `WHERE ${where.join(' AND ')}` : ''} ORDER BY id DESC LIMIT ?`,
    [...args, limit + 1],
  );
  const page = rows.slice(0, limit);
  return {
    items: page.map(toWire),
    nextCursor: rows.length > limit ? (page.at(-1)?.id ?? null) : null,
  };
}

/** Runs that hold or wait for a process: what the reconciler checks at startup (§7.3). */
export function active(db: Db): RunRecord[] {
  return selectRuns(db, "WHERE state NOT IN ('exited', 'killed', 'interrupted') ORDER BY id", []);
}

/** Socket identity (§10.4): the token an agent's `capi` presents → its run. Live runs only. */
export function byToken(db: Db, token: string): RunRecord | null {
  if (token === '') return null;
  const [run] = selectRuns(
    db,
    "WHERE run_token = ? AND state NOT IN ('exited', 'killed', 'interrupted')",
    [token],
  );
  return run ?? null;
}

/** Internal view, with process details, for the daemon. */
export function record(db: Db, ref: string): RunRecord {
  return loadRun(db, resolveId(db, 'run', ref));
}

/**
 * One row per agent session with what it cost (§8.3). A resumed session reports a running total
 * that carries on from the process before it (Claude Code 2.1.351, both statusLine and stream-json,
 * measured on the Mac mini), so summing its runs would count the earlier spend twice: take each
 * session's highest total instead. Runs that never reported a cost count for nothing.
 */
export const SESSION_COSTS = `SELECT task_id, role, max(cost_usd) AS usd, max(cost_is_estimate) AS est
  FROM runs WHERE cost_usd IS NOT NULL GROUP BY coalesce(session_ref, id)`;

/**
 * Session costs summed by role. A task's subtree includes archived children: hiding work does not
 * refund it.
 */
export function cost(db: Db, p: ParsedParamsOf<'run.cost'>): ResultOf<'run.cost'> {
  const rows =
    p.taskId === undefined
      ? db
          .prepare(
            `SELECT role, task_id IS NULL AS no_task, sum(usd) AS usd, max(est) AS est, count(*) AS n
             FROM (${SESSION_COSTS}) GROUP BY role, task_id IS NULL`,
          )
          .all()
      : db
          .prepare(
            `WITH RECURSIVE sub(id) AS (
               SELECT ? UNION ALL SELECT t.id FROM tasks t JOIN sub ON t.parent_id = sub.id
             )
             SELECT role, 0 AS no_task, sum(usd) AS usd, max(est) AS est, count(*) AS n
             FROM (${SESSION_COSTS}) WHERE task_id IN (SELECT id FROM sub) GROUP BY role`,
          )
          .all(resolveId(db, 'task', p.taskId));
  const zero = (): CostSum => ({ usd: 0, isEstimate: false, sessions: 0 });
  const add = (into: CostSum, usd: number, est: boolean, n: number): void => {
    into.usd += usd;
    into.isEstimate ||= est;
    into.sessions += n;
  };
  const byRole = { captain: zero(), leader: zero(), worker: zero(), verifier: zero() };
  const tasks = zero();
  const captain = zero();
  for (const raw of rows) {
    const r = asRecord(raw);
    const role = RoleSchema.parse(r['role']);
    const usd = typeof r['usd'] === 'number' ? r['usd'] : 0;
    const est = r['est'] === 1;
    const n = typeof r['n'] === 'number' ? r['n'] : 0;
    add(byRole[role], usd, est, n);
    // A run with no task is Captain's own; anything on a task is the task's, whatever its role.
    add(r['no_task'] === 1 ? captain : tasks, usd, est, n);
  }
  return { tasks, captain: p.taskId === undefined ? captain : null, byRole };
}
