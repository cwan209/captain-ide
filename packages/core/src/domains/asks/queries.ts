import {
  CaptainError,
  type Ask,
  type AskTree,
  type ParsedParamsOf,
  type ResultOf,
  type Task,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { resolveId } from '../../sql.ts';
import { allTasks } from '../tasks/rows.ts';
import { askFromRow, ASK_SELECT, loadAsk } from './rows.ts';

export function get(db: Db, ref: string): ResultOf<'ask.answer'> {
  return { ask: loadAsk(db, resolveId(db, 'ask', ref)) };
}

/** Newest first; the cursor is the last id of the previous page. */
export function list(db: Db, p: ParsedParamsOf<'ask.list'>): ResultOf<'ask.list'> {
  const where: string[] = [];
  const args: unknown[] = [];
  if (p.state !== undefined) {
    where.push('state = ?');
    args.push(p.state);
  }
  if (p.routeTo !== undefined) {
    where.push('route_to = ?');
    args.push(p.routeTo);
  }
  if (p.taskId !== undefined) {
    where.push('task_id = ?');
    args.push(resolveId(db, 'task', p.taskId));
  }
  if (p.cursor !== undefined) {
    if (!/^a_[0-9a-f]{32}$/.test(p.cursor)) throw new CaptainError('validation', 'bad cursor');
    where.push('id < ?');
    args.push(p.cursor);
  }
  const limit = p.limit ?? 50;
  const rows = db
    .prepare(
      `${ASK_SELECT} ${where.length > 0 ? `WHERE ${where.join(' AND ')}` : ''} ORDER BY id DESC LIMIT ?`,
    )
    .all(...args, limit + 1)
    .map(askFromRow);
  const page = rows.slice(0, limit);
  return { items: page, nextCursor: rows.length > limit ? (page.at(-1)?.id ?? null) : null };
}

/**
 * Open asks grouped by top-level tree (design §2, "review tree by tree"): trees in the order the task
 * list shows them, each tree's asks in depth-first tree order and oldest first on one task, so a
 * person answers a whole tree before moving on. Trees with nothing open are left out.
 */
export function trees(db: Db, p: ParsedParamsOf<'ask.trees'>): ResultOf<'ask.trees'> {
  const routeTo = p.routeTo ?? 'user';
  const open = db
    .prepare(`${ASK_SELECT} WHERE state = 'open' AND route_to = ? ORDER BY id`)
    .all(routeTo)
    .map(askFromRow);
  const tasks = allTasks(db);
  const kids = new Map<string | null, Task[]>();
  for (const t of tasks) {
    const list = kids.get(t.parentId);
    if (list === undefined) kids.set(t.parentId, [t]);
    else list.push(t);
  }
  // Position of each task in a depth-first walk, and the root it hangs under.
  const pos = new Map<string, number>();
  const rootOf = new Map<string, Task>();
  const walk = (t: Task, root: Task): void => {
    pos.set(t.id, pos.size);
    rootOf.set(t.id, root);
    for (const c of kids.get(t.id) ?? []) walk(c, root);
  };
  for (const top of kids.get(null) ?? []) walk(top, top);

  const byRoot = new Map<string, { root: Task; asks: Ask[] }>();
  const loose: Ask[] = [];
  for (const a of open) {
    const root = a.taskId === null ? undefined : rootOf.get(a.taskId);
    if (root === undefined) {
      loose.push(a);
      continue;
    }
    const g = byRoot.get(root.id);
    if (g === undefined) byRoot.set(root.id, { root, asks: [a] });
    else g.asks.push(a);
  }
  const at = (a: Ask): number => (a.taskId === null ? 0 : (pos.get(a.taskId) ?? 0));
  const out: AskTree[] = [...byRoot.values()]
    .sort((x, y) => (pos.get(x.root.id) ?? 0) - (pos.get(y.root.id) ?? 0))
    // Array.sort is stable: asks on one task keep their oldest-first order.
    .map((g) => ({
      rootId: g.root.id,
      title: g.root.title,
      asks: [...g.asks].sort((x, y) => at(x) - at(y)),
    }));
  return { trees: out, loose };
}

/** The open permission ask standing for one agent request, if any (the hook waits on it). */
export function openPermission(db: Db, p: { runId: string; requestId: string }): Ask | null {
  const row: unknown = db
    .prepare(
      `${ASK_SELECT} WHERE run_id = ? AND request_id = ? AND kind = 'permission' AND state = 'open' ORDER BY id DESC LIMIT 1`,
    )
    .get(p.runId, p.requestId);
  return row === undefined ? null : askFromRow(row);
}

/** Open permission asks of a run, oldest first, with the request each stands for. */
export function openPermissionsOfRun(
  db: Db,
  runId: string,
): { ask: Ask; requestId: string | null }[] {
  return db
    .prepare(
      `${ASK_SELECT} WHERE run_id = ? AND kind = 'permission' AND state = 'open' ORDER BY id`,
    )
    .all(runId)
    .map((row) => ({
      ask: askFromRow(row),
      requestId: (row as { request_id: string | null }).request_id,
    }));
}

/** Open `stuck` asks about a run: moot once the run has ended. */
/** Every open ask about a run (its own, or about it, like a message it could not be given). */
export function openOfRun(db: Db, runId: string): Ask[] {
  return db
    .prepare(`${ASK_SELECT} WHERE run_id = ? AND state = 'open' ORDER BY id`)
    .all(runId)
    .map(askFromRow);
}

export function openStuckOfRun(db: Db, runId: string): Ask[] {
  return db
    .prepare(`${ASK_SELECT} WHERE run_id = ? AND kind = 'stuck' AND state = 'open' ORDER BY id`)
    .all(runId)
    .map(askFromRow);
}
