import { CaptainError, RunSchema, type Run } from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { fromRow, insertRow, toColumns, updateRow } from '../../sql.ts';

/**
 * A run as the daemon sees it: the wire `Run` plus process details and the run token, which never
 * leave the daemon (protocol entities/run.ts).
 */
export interface RunRecord extends Run {
  pid: number | null;
  pgid: number | null;
  sid: number | null;
  pidStart: string | null;
  daemonEpoch: number | null;
  /** Secret. Never put it in an event payload or a wire response. */
  runToken: string;
  logPath: string;
  lastOutputAt: string | null;
  /**
   * The session's spend before this run, taken off the running total the agent reports, so
   * `costUsd` is what this run spent (#182). Null until the run reports a cost.
   */
  costBaseUsd: number | null;
}

export const RUN_COLUMNS: ReadonlySet<string> = new Set([
  'id',
  'task_id',
  'role',
  'purpose',
  'adapter',
  'model',
  'effort',
  'cwd',
  'session_ref',
  'resumed_from',
  'pid',
  'pgid',
  'sid',
  'pid_start',
  'daemon_epoch',
  'state',
  'confidence',
  'taken_over',
  'run_token',
  'last_signal',
  'last_signal_at',
  'last_output_at',
  'log_path',
  'tokens_in',
  'tokens_out',
  'cost_usd',
  'cost_is_estimate',
  'cost_base_usd',
  'ctx_tokens',
  'ctx_window',
  'ctx_pct',
  'diff_stat',
  'exit_code',
  'created_at',
  'started_at',
  'ended_at',
]);

const SELECT = `SELECT ${[...RUN_COLUMNS].join(', ')} FROM runs`;

const intOrNull = (v: unknown, col: string): number | null => {
  if (v === null || (typeof v === 'number' && Number.isInteger(v))) return v;
  throw new Error(`runs.${col}: expected an integer`);
};
const numOrNull = (v: unknown, col: string): number | null => {
  if (v === null || typeof v === 'number') return v;
  throw new Error(`runs.${col}: expected a number`);
};
const strOrNull = (v: unknown, col: string): string | null => {
  if (v === null || typeof v === 'string') return v;
  throw new Error(`runs.${col}: expected text`);
};
const str = (v: unknown, col: string): string => {
  if (typeof v === 'string') return v;
  throw new Error(`runs.${col}: expected text`);
};

export function runFromRow(row: unknown): RunRecord {
  const o = fromRow(row);
  return {
    ...RunSchema.parse(o),
    pid: intOrNull(o['pid'], 'pid'),
    pgid: intOrNull(o['pgid'], 'pgid'),
    sid: intOrNull(o['sid'], 'sid'),
    pidStart: strOrNull(o['pidStart'], 'pid_start'),
    daemonEpoch: intOrNull(o['daemonEpoch'], 'daemon_epoch'),
    runToken: str(o['runToken'], 'run_token'),
    logPath: str(o['logPath'], 'log_path'),
    lastOutputAt: strOrNull(o['lastOutputAt'], 'last_output_at'),
    costBaseUsd: numOrNull(o['costBaseUsd'], 'cost_base_usd'),
  };
}

/** The wire view: strips everything RunSchema does not list (pids, token, log path). */
export const toWire = (r: RunRecord): Run => RunSchema.parse(r);

/** What goes into event payloads: everything but the token. */
export function forEvent(r: Partial<RunRecord>): Partial<RunRecord> {
  const out = { ...r };
  delete out.runToken;
  return out;
}

export function findRun(db: Db, id: string): RunRecord | null {
  const row: unknown = db.prepare(`${SELECT} WHERE id = ?`).get(id);
  return row === undefined ? null : runFromRow(row);
}

export function loadRun(db: Db, id: string): RunRecord {
  const r = findRun(db, id);
  if (r === null) throw new CaptainError('not_found', `no run ${id}`);
  return r;
}

export function runsOfTasks(db: Db, taskIds: readonly string[]): RunRecord[] {
  if (taskIds.length === 0) return [];
  return db
    .prepare(`${SELECT} WHERE task_id IN (${taskIds.map(() => '?').join(', ')}) ORDER BY id`)
    .all(...taskIds)
    .map(runFromRow);
}

export function selectRuns(db: Db, where: string, args: readonly unknown[]): RunRecord[] {
  return db
    .prepare(`${SELECT} ${where}`)
    .all(...args)
    .map(runFromRow);
}

export function insertRun(db: Db, run: RunRecord): void {
  insertRow(db, 'runs', toColumns(run, RUN_COLUMNS));
}

export function writeRun(db: Db, id: string, patch: Partial<RunRecord>): void {
  updateRow(db, 'runs', id, toColumns(patch, RUN_COLUMNS));
}
