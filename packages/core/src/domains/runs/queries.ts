import {
  CaptainError,
  isLive,
  RunStateSchema,
  type ParsedParamsOf,
  type ResultOf,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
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
