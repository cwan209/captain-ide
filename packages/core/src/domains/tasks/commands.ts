import {
  CaptainError,
  TaskSchema,
  isTerminal,
  type ParsedParamsOf,
  type Task,
  type TaskDep,
  type TaskId,
  type TaskPatch,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { definedOnly, diff, resolveId } from '../../sql.ts';
import { command, type Tx } from '../../tx.ts';
import { dismissOpenAsks } from '../asks/commands.ts';
import { runsOfTasks } from '../runs/rows.ts';
import { childrenOf, findTask, insertTask, loadTask, subtreeIds, writeTask } from './rows.ts';

const asTaskId = (id: string): TaskId => TaskSchema.shape.id.parse(id);
const resolveTask = (db: Db, ref: string): Task => loadTask(db, resolveId(db, 'task', ref));

export const create = command(
  'task.create',
  (tx, p: ParsedParamsOf<'task.create'>): { task: Task } => {
    const { db, ctx } = tx;
    const parent = p.parentId === undefined ? null : resolveTask(db, p.parentId);
    if (parent !== null && parent.archivedAt !== null) {
      throw new CaptainError('conflict', `parent ${parent.id} is archived`, 'unarchive it first');
    }
    const task: Task = {
      id: asTaskId(tx.newId('task')),
      parentId: parent?.id ?? null,
      ord: ordFor(db, parent?.id ?? null, p.before),
      title: p.title,
      brief: p.brief ?? '',
      acceptance: p.acceptance ?? '',
      phase: p.phase ?? parent?.phase ?? 'approved',
      archivedAt: null,
      intent: 'todo',
      model: p.model ?? null,
      effort: p.effort ?? null,
      size: p.size ?? null,
      leaderRunId: null,
      pickedRunId: null,
      version: 0,
      createdAt: ctx.now,
      updatedAt: ctx.now,
    };
    insertTask(db, task);
    tx.emit({ type: 'task.created', entity: 'task', entityId: task.id, payload: { task } });
    return { task };
  },
);

export const update = command(
  'task.update',
  (
    tx,
    p: { id: string; expectVersion: number; patch: TaskPatch },
  ): { task: Task; changed: boolean } => {
    const before = casLoad(tx, p.id, p.expectVersion);
    const merged: Task = { ...before, ...definedOnly(p.patch) };
    if (diff(before, merged) === null) return { task: before, changed: false };
    const after: Task = { ...merged, version: before.version + 1, updatedAt: tx.ctx.now };
    writeChange(tx, 'task.updated', before, after);
    return { task: after, changed: true };
  },
);

export const move = command(
  'task.move',
  (
    tx,
    p: {
      id: string;
      expectVersion: number;
      newParentId: string | null;
      before?: string | undefined;
    },
  ): { task: Task } => {
    const { db } = tx;
    const before = casLoad(tx, p.id, p.expectVersion);
    const parent = p.newParentId === null ? null : resolveTask(db, p.newParentId);
    if (parent !== null) {
      if (parent.archivedAt !== null)
        throw new CaptainError('conflict', `${parent.id} is archived`);
      for (
        let at: Task | null = parent;
        at !== null;
        at = at.parentId ? findTask(db, at.parentId) : null
      ) {
        if (at.id === before.id) {
          throw new CaptainError('validation', 'a task cannot move under itself or its descendant');
        }
      }
    }
    const after: Task = {
      ...before,
      parentId: parent?.id ?? null,
      ord: ordFor(db, parent?.id ?? null, p.before, before.id),
      version: before.version + 1,
      updatedAt: tx.ctx.now,
    };
    writeChange(tx, 'task.moved', before, after);
    return { task: after };
  },
);

export const addDep = command(
  'task.addDep',
  (tx, p: { blockerId: string; blockedId: string }): { dep: TaskDep; added: boolean } => {
    const { db } = tx;
    const dep = {
      blockerId: asTaskId(resolveId(db, 'task', p.blockerId)),
      blockedId: asTaskId(resolveId(db, 'task', p.blockedId)),
    };
    if (dep.blockerId === dep.blockedId) {
      throw new CaptainError('validation', 'a task cannot block itself');
    }
    const exists = db
      .prepare('SELECT 1 FROM task_deps WHERE blocker_id = ? AND blocked_id = ?')
      .get(dep.blockerId, dep.blockedId);
    if (exists !== undefined) return { dep, added: false };
    // A cycle exists if the blocker is already (transitively) blocked by the blocked task.
    const cycle = db
      .prepare(
        `WITH RECURSIVE down(id) AS (
           SELECT blocked_id FROM task_deps WHERE blocker_id = ?
           UNION SELECT d.blocked_id FROM task_deps d JOIN down ON d.blocker_id = down.id
         ) SELECT 1 FROM down WHERE id = ?`,
      )
      .get(dep.blockedId, dep.blockerId);
    if (cycle !== undefined) {
      throw new CaptainError('validation', 'this dependency would create a cycle', undefined, dep);
    }
    db.prepare('INSERT INTO task_deps (blocker_id, blocked_id) VALUES (?, ?)').run(
      dep.blockerId,
      dep.blockedId,
    );
    tx.emit({
      type: 'task.deps_changed',
      entity: 'task',
      entityId: dep.blockedId,
      payload: { added: dep },
    });
    return { dep, added: true };
  },
);

export const removeDep = command(
  'task.removeDep',
  (tx, p: { blockerId: string; blockedId: string }): { removed: boolean } => {
    const { db } = tx;
    const dep = {
      blockerId: resolveId(db, 'task', p.blockerId),
      blockedId: resolveId(db, 'task', p.blockedId),
    };
    const res = db
      .prepare('DELETE FROM task_deps WHERE blocker_id = ? AND blocked_id = ?')
      .run(dep.blockerId, dep.blockedId);
    if (res.changes === 0) return { removed: false };
    tx.emit({
      type: 'task.deps_changed',
      entity: 'task',
      entityId: dep.blockedId,
      payload: { removed: dep },
    });
    return { removed: true };
  },
);

/** Notes and evidence live only in the event log: they are history, not state. */
export const log = command('task.log', (tx, p: ParsedParamsOf<'task.log'>): { seq: number } => {
  const task = resolveTask(tx.db, p.id);
  const ev = tx.emit({
    type: 'task.logged',
    entity: 'task',
    entityId: task.id,
    payload: { kind: p.kind, text: p.text },
  });
  return { seq: ev.seq };
});

/**
 * The database half of `task.archive` (§5.9). Worktree removal is the daemon's, after this commits.
 * Refuses while any run in the subtree holds (or waits for) a process: the caller stops them first.
 */
export const archive = command(
  'task.archive',
  (tx, p: { id: string }): { archived: TaskId[]; asksDismissed: number } => {
    const { db, ctx } = tx;
    const root = resolveTask(db, p.id);
    const ids = subtreeIds(db, root.id);
    const live = liveRunsIn(db, ids);
    if (live.length > 0) {
      throw new CaptainError(
        'forbidden',
        `${live.length} run(s) in this subtree are still active`,
        'stop them first (--stop-runs)',
        { runs: live },
      );
    }
    const archived: TaskId[] = [];
    for (const id of ids) {
      const t = loadTask(db, id);
      if (t.archivedAt !== null) continue;
      writeTask(db, id, { archivedAt: ctx.now, version: t.version + 1, updatedAt: ctx.now });
      archived.push(id);
    }
    const asksDismissed = dismissOpenAsks(tx, ids, 'task archived');
    if (archived.length > 0) {
      tx.emit({
        type: 'task.archived',
        entity: 'task',
        entityId: root.id,
        payload: { ids: archived, archivedAt: ctx.now },
      });
    }
    return { archived, asksDismissed };
  },
);

export const unarchive = command(
  'task.unarchive',
  (tx, p: { id: string }): { restored: TaskId[] } => {
    const { db, ctx } = tx;
    const root = resolveTask(db, p.id);
    const parent = root.parentId === null ? null : loadTask(db, root.parentId);
    if (parent !== null && parent.archivedAt !== null) {
      throw new CaptainError('conflict', `parent ${parent.id} is archived`, 'unarchive it instead');
    }
    const restored: TaskId[] = [];
    for (const id of subtreeIds(db, root.id)) {
      const t = loadTask(db, id);
      if (t.archivedAt === null) continue;
      writeTask(db, id, { archivedAt: null, version: t.version + 1, updatedAt: ctx.now });
      restored.push(id);
    }
    if (restored.length > 0) {
      tx.emit({
        type: 'task.unarchived',
        entity: 'task',
        entityId: root.id,
        payload: { ids: restored },
      });
    }
    return { restored };
  },
);

function casLoad(tx: Tx, ref: string, expectVersion: number): Task {
  const task = resolveTask(tx.db, ref);
  if (task.version !== expectVersion) {
    throw new CaptainError(
      'conflict',
      `task ${task.id} is at version ${task.version}, not ${expectVersion}`,
      're-read the task and apply your change to the current value',
      { current: task },
    );
  }
  return task;
}

function writeChange(tx: Tx, type: 'task.updated' | 'task.moved', before: Task, after: Task): void {
  const d = diff(before, after);
  if (d === null) return;
  writeTask(tx.db, before.id, d.after);
  tx.emit({ type, entity: 'task', entityId: before.id, payload: d });
}

/**
 * Sibling order is a REAL so an insert touches one row. Halving can run out of precision after ~50
 * inserts at the same spot; renumbering would rewrite siblings, so it waits until that happens.
 */
function ordFor(db: Db, parentId: TaskId | null, beforeRef?: string, self?: TaskId): number {
  const siblings = childrenOf(db, parentId).filter((t) => t.id !== self);
  if (beforeRef === undefined) return (siblings.at(-1)?.ord ?? 0) + 1;
  const beforeId = resolveId(db, 'task', beforeRef);
  const i = siblings.findIndex((t) => t.id === beforeId);
  const next = siblings[i];
  if (next === undefined) {
    throw new CaptainError('validation', `${beforeRef} is not a sibling at the target position`);
  }
  const prev = siblings[i - 1];
  return prev === undefined ? next.ord - 1 : (prev.ord + next.ord) / 2;
}

function liveRunsIn(db: Db, taskIds: readonly string[]): string[] {
  return runsOfTasks(db, taskIds)
    .filter((r) => !isTerminal(r.state))
    .map((r) => r.id);
}
