import {
  CaptainError,
  CleanupJobIdSchema,
  TaskSchema,
  type CleanupJobId,
  isTerminal,
  type ParsedParamsOf,
  type PlanProblem,
  type RunId,
  type Task,
  type TaskDep,
  type TaskId,
  type TaskPatch,
} from '@captain/protocol';
import type { Db } from '../../db/types.ts';
import { definedOnly, diff, resolveId } from '../../sql.ts';
import { command, type Tx } from '../../tx.ts';
import { dismissOpenAsks } from '../asks/commands.ts';
import { insertJob, type CleanupItem } from '../cleanup/rows.ts';
import { runsOfTasks, selectRuns, writeRun } from '../runs/rows.ts';
import { worktreesOf } from '../worktrees/rows.ts';
import { deadlocked } from './derive.ts';
import {
  allDeps,
  allTasks,
  childrenOf,
  findTask,
  insertTask,
  loadTask,
  subtreeIds,
  writeTask,
} from './rows.ts';

const asTaskId = (id: string): TaskId => TaskSchema.shape.id.parse(id);
const resolveTask = (db: Db, ref: string): Task => loadTask(db, resolveId(db, 'task', ref));

const NO_REPO = { none: true } as const;

function rootIdOf(db: Db, task: Task): string {
  let at = task;
  while (at.parentId !== null) at = loadTask(db, at.parentId);
  return at.id;
}

/**
 * Where a task's tree works: its top-level task's repo (§15.1; null is the workspace), or no
 * repository at all (§15.2).
 */
function treeRepo(db: Db, task: Task): string | null | { none: true } {
  let at = task;
  while (at.parentId !== null) at = loadTask(db, at.parentId);
  return at.noRepo ? NO_REPO : at.repo;
}

function sameRepo(a: string, b: string): boolean {
  const norm = (r: string) => r.replace(/^\.\//, '').replace(/\/+$/, '');
  return norm(a) === norm(b);
}

/** A tree's repository is fixed once any of it has a worktree: branches live in that repository. */
function refuseRepoChange(db: Db, task: Task, what: string): void {
  if (worktreesOf(db, subtreeIds(db, task.id)).length > 0) {
    throw new CaptainError(
      'conflict',
      `${what}: ${task.id}'s tree already has worktrees in its repository`,
      'make a new task in the other repository instead',
    );
  }
}

export const create = command(
  'task.create',
  (tx, p: ParsedParamsOf<'task.create'>): { task: Task } => {
    const { db, ctx } = tx;
    const parent = p.parentId === undefined ? null : resolveTask(db, p.parentId);
    if (parent !== null && parent.archivedAt !== null) {
      throw new CaptainError('conflict', `parent ${parent.id} is archived`, 'unarchive it first');
    }
    // A subtask works where its tree does. Repeating the tree's own choice is harmless (Captain
    // passed --no-repo to subtasks of a no-repo tree on the Mac mini, 12/17); anything else is not.
    // Captain also kept passing the tree's own --repo to subtasks (Mac mini 12/17): accepted too.
    if (parent !== null && (p.repo !== undefined || p.noRepo !== undefined)) {
      const tree = treeRepo(db, parent);
      const same =
        p.repo === undefined
          ? (p.noRepo === true) === (tree === NO_REPO)
          : p.noRepo !== true && typeof tree === 'string' && sameRepo(p.repo, tree);
      if (!same) {
        const where =
          tree === NO_REPO
            ? 'in no repository'
            : typeof tree === 'string'
              ? `in ${tree}`
              : 'in the workspace';
        throw new CaptainError(
          'validation',
          `a subtask works where its tree does (${where}); leave --repo and --no-repo off subtasks: the top-level task sets them`,
          `run the same command without them (the tree's top-level task: capi task get ${rootIdOf(db, parent)})`,
        );
      }
    }
    const isOption = p.option === true;
    if (isOption) refuseBadOption(parent, p.phase);
    if (p.repo !== undefined && p.noRepo === true) {
      throw new CaptainError('validation', 'a task has a repo or noRepo, not both');
    }
    const task: Task = {
      id: asTaskId(tx.newId('task')),
      parentId: parent?.id ?? null,
      ord: ordFor(db, parent?.id ?? null, p.before),
      title: p.title,
      brief: p.brief ?? '',
      acceptance: p.acceptance ?? '',
      phase: isOption ? 'draft' : (p.phase ?? parent?.phase ?? 'approved'),
      archivedAt: null,
      intent: 'todo',
      model: p.model ?? null,
      effort: p.effort ?? null,
      size: p.size ?? null,
      leaderRunId: null,
      pickedRunId: null,
      repo: parent === null ? (p.repo ?? null) : null,
      isOption,
      noRepo: parent === null && p.noRepo === true,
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
    if (typeof p.patch.repo === 'string' && p.patch.noRepo === true) {
      throw new CaptainError('validation', 'a task has a repo or noRepo, not both');
    }
    const merged: Task = { ...before, ...definedOnly(p.patch) };
    // The two exclude each other (§15.2): naming one clears the other.
    if (typeof p.patch.repo === 'string') merged.noRepo = false;
    if (p.patch.noRepo === true) merged.repo = null;
    if (diff(before, merged) === null) return { task: before, changed: false };
    if (merged.repo !== before.repo || merged.noRepo !== before.noRepo) {
      if (before.parentId !== null) {
        throw new CaptainError(
          'validation',
          'a subtask works in its tree’s repository; set repo on the top-level task',
        );
      }
      refuseRepoChange(tx.db, before, 'repo cannot change');
    }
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
    // The moved subtree keeps working where it did, or must not have started anywhere yet.
    const fromRepo = treeRepo(db, before);
    const toRepo = parent === null ? fromRepo : treeRepo(db, parent);
    if (toRepo !== fromRepo) refuseRepoChange(db, before, 'this move changes its repository');
    const after: Task = {
      ...before,
      parentId: parent?.id ?? null,
      repo: parent === null && typeof fromRepo === 'string' ? fromRepo : null,
      noRepo: parent === null && fromRepo === NO_REPO,
      ord: ordFor(db, parent?.id ?? null, p.before, before.id),
      version: before.version + 1,
      updatedAt: tx.ctx.now,
    };
    const tasks = allTasks(db).map((t) => (t.id === after.id ? after : t));
    refuseNewDeadlock(db, tasks, allDeps(db), 'this move');
    writeChange(tx, 'task.moved', before, after);
    return { task: after };
  },
);

/**
 * Record a task's leader run (§11). Daemon-internal, not a protocol method: the scheduler sets it
 * when it starts a leader, and it stays as a record that this tree has had one.
 */
export const setLeader = command(
  'task.setLeader',
  (tx, p: { id: string; runId: RunId }): { task: Task } => {
    const before = resolveTask(tx.db, p.id);
    const after: Task = {
      ...before,
      leaderRunId: p.runId,
      version: before.version + 1,
      updatedAt: tx.ctx.now,
    };
    writeChange(tx, 'task.updated', before, after);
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
    refuseNewDeadlock(db, allTasks(db), [...allDeps(db), dep], 'this dependency');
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

/**
 * Dependency cycles are caught above, but a dependency can also deadlock with tree edges: a parent
 * finishes only after its children, so "P blocks X" plus "X blocks a child of P" can never run.
 */
function refuseNewDeadlock(db: Db, tasks: Task[], deps: TaskDep[], what: string): void {
  const before = deadlocked(allTasks(db), allDeps(db));
  const added = [...deadlocked(tasks, deps)].filter((id) => !before.has(id));
  if (added.length > 0) {
    throw new CaptainError(
      'validation',
      `${what} would deadlock with the task tree: ${added.join(', ')} could never start`,
      'a parent finishes only after all its children, so a child cannot wait on what waits on its parent',
      { deadlocked: added },
    );
  }
}

/**
 * Approve a plan (§5.2, §12): validate the draft part of the subtree and turn it approved in one
 * transaction. Only drafts change; approved tasks in the subtree are left as they are.
 */
export const approve = command(
  'plan.approve',
  (tx, p: ParsedParamsOf<'plan.approve'>): { approved: TaskId[]; task: Task } => {
    const { db } = tx;
    const root = casLoad(tx, p.id, p.expectVersion);
    const tasks = allTasks(db);
    const byId = new Map(tasks.map((t) => [t.id, t]));
    const inSubtree = new Set(subtreeIds(db, root.id));
    const drafts = tasks.filter(
      (t) =>
        inSubtree.has(t.id) &&
        t.phase === 'draft' &&
        t.archivedAt === null &&
        t.intent !== 'cancelled',
    );
    if (drafts.length === 0) return { approved: [], task: root };

    const problems: PlanProblem[] = [];
    const parent = root.parentId === null ? undefined : byId.get(root.parentId);
    if (parent?.phase === 'draft') {
      problems.push({
        taskId: root.id,
        problem: 'parent_is_draft',
        message: `its parent ${parent.id} is still a draft: approve the parent's plan`,
      });
    }
    const hasKids = new Set(
      tasks.filter((t) => t.archivedAt === null && t.intent !== 'cancelled').map((t) => t.parentId),
    );
    for (const t of drafts) {
      if (hasKids.has(t.id)) continue;
      if (t.brief.trim() === '') {
        problems.push({ taskId: t.id, problem: 'no_brief', message: `"${t.title}" has no brief` });
      }
      if (t.acceptance.trim() === '') {
        problems.push({
          taskId: t.id,
          problem: 'no_acceptance',
          message: `"${t.title}" has no acceptance criteria`,
        });
      }
    }
    const live = (t: Task) => t.archivedAt === null && t.intent !== 'cancelled';
    const optionParents = new Set(
      tasks.filter((t) => inSubtree.has(t.id) && t.isOption && live(t)).map((t) => t.parentId),
    );
    for (const id of optionParents) {
      const t = id === null ? undefined : byId.get(id);
      if (t === undefined) continue;
      problems.push({
        taskId: t.id,
        problem: 'unpicked_options',
        message: `"${t.title}" still has plan options to choose from: pick one (capi plan pick)`,
      });
    }
    const stuck = deadlocked(tasks, allDeps(db));
    for (const t of drafts) {
      if (stuck.has(t.id)) {
        problems.push({
          taskId: t.id,
          problem: 'deadlock',
          message: `"${t.title}" waits on a cycle of dependencies and could never start`,
        });
      }
    }
    if (problems.length > 0) {
      throw new CaptainError(
        'validation',
        `the plan has ${problems.length} problem(s): ${problems.map((x) => x.message).join('; ')}`,
        problems.some((x) => x.problem === 'unpicked_options')
          ? 'pick one option first (capi plan pick <option> --expect-version <v>), then approve again'
          : 'fix them (capi task set / task unblock) and approve again',
        { problems },
      );
    }

    const approved: TaskId[] = [];
    let task = root;
    for (const t of drafts) {
      const after: Task = {
        ...t,
        phase: 'approved',
        version: t.version + 1,
        updatedAt: tx.ctx.now,
      };
      writeChange(tx, 'task.updated', t, after);
      approved.push(t.id);
      if (t.id === root.id) task = after;
    }
    return { approved, task };
  },
);

/**
 * Pick one plan option (#108): its subtasks move up under the planned task, in place of the
 * options; every option (the picked one, now empty, included) is archived with its subtree, so the
 * ones not picked stay readable and can be unarchived. Dependencies between a kept task and an
 * archived one are removed: a kept task must not wait on work that will never run.
 */
export const pick = command(
  'plan.pick',
  (tx, p: ParsedParamsOf<'plan.pick'>): { parentId: TaskId; kept: TaskId[]; dropped: TaskId[] } => {
    const { db, ctx } = tx;
    const option = casLoad(tx, p.id, p.expectVersion);
    if (!option.isOption || option.parentId === null) {
      throw new CaptainError('validation', `${option.id} is not a plan option`);
    }
    if (option.archivedAt !== null || option.intent === 'cancelled') {
      throw new CaptainError('conflict', `option ${option.id} is archived or cancelled`);
    }
    const parentId = option.parentId;
    const options = childrenOf(db, parentId).filter((t) => t.isOption && t.archivedAt === null);
    const dropped = options.filter((t) => t.id !== option.id).map((t) => t.id);

    const kept: TaskId[] = [];
    for (const kid of childrenOf(db, option.id)) {
      if (kid.archivedAt !== null) continue;
      const after: Task = {
        ...kid,
        parentId,
        // Before the option itself: the kept subtasks take the options' place, in their order.
        ord: ordFor(db, parentId, option.id, kid.id),
        version: kid.version + 1,
        updatedAt: ctx.now,
      };
      writeChange(tx, 'task.moved', kid, after);
      kept.push(kid.id);
    }

    const gone = new Set<string>();
    for (const o of options) {
      const ids = subtreeIds(db, o.id);
      const live = liveRunsIn(db, ids);
      if (live.length > 0) {
        throw new CaptainError('forbidden', `option ${o.id} has active runs`, 'stop them first', {
          runs: live,
        });
      }
      const archived: TaskId[] = [];
      for (const id of ids) {
        const t = loadTask(db, id);
        if (t.archivedAt !== null) continue;
        writeTask(db, id, { archivedAt: ctx.now, version: t.version + 1, updatedAt: ctx.now });
        archived.push(id);
        gone.add(id);
      }
      dismissOpenAsks(tx, ids, 'plan option not picked');
      if (archived.length > 0) {
        tx.emit({
          type: 'task.archived',
          entity: 'task',
          entityId: o.id,
          payload: { ids: archived, archivedAt: ctx.now },
        });
      }
    }
    for (const dep of allDeps(db)) {
      if (gone.has(dep.blockerId) === gone.has(dep.blockedId)) continue;
      db.prepare('DELETE FROM task_deps WHERE blocker_id = ? AND blocked_id = ?').run(
        dep.blockerId,
        dep.blockedId,
      );
      tx.emit({
        type: 'task.deps_changed',
        entity: 'task',
        entityId: dep.blockedId,
        payload: { removed: dep },
      });
    }
    tx.emit({
      type: 'plan.picked',
      entity: 'task',
      entityId: parentId,
      payload: { picked: option.id, title: option.title, kept, dropped },
    });
    return { parentId, kept, dropped };
  },
);

/** Options are alternatives inside a plan: only under a draft task, never under another option. */
function refuseBadOption(parent: Task | null, phase: Task['phase'] | undefined): void {
  if (parent === null) {
    throw new CaptainError('validation', 'a plan option needs a parent: the task it splits');
  }
  if (parent.phase !== 'draft') {
    throw new CaptainError(
      'validation',
      `${parent.id} is not a draft: options are offered only while its plan is open`,
    );
  }
  if (parent.isOption) {
    throw new CaptainError(
      'validation',
      `${parent.id} is itself an option: put subtasks under it, not options`,
    );
  }
  if (phase === 'approved') {
    throw new CaptainError('validation', 'a plan option is always a draft');
  }
}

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

export interface DeleteResult {
  root: { id: TaskId; title: string };
  tasks: number;
  runs: number;
  asks: number;
  eventsPurged: number;
  /** Run log files to remove; the daemon also derives keyframe dirs from them. */
  logPaths: string[];
  /** Worktree directories still on disk; the cleanup job removes them (§5.9). */
  worktrees: string[];
  cleanupJobId: CleanupJobId | null;
}

/**
 * Hard delete of a subtree (§5.9), the one exception to the append-only log. In one transaction:
 * delete the rows, purge every event about them (so a replay can't resurrect the tree), append a
 * `task.deleted` tombstone, and record a cleanup job for the files the daemon removes afterwards.
 *
 * Events about the deleted rows include dependency changes on surviving tasks that name a deleted
 * blocker or blocked task. References from surviving rows (a run resumed from a deleted run) are
 * cleared with ordinary update events, so replaying what remains reaches the same state.
 */
export const remove = command(
  'task.delete',
  (tx, p: { id: string; deleteBranches?: readonly string[] }): DeleteResult => {
    const { db, ctx } = tx;
    const root = resolveTask(db, p.id);
    const taskIds = subtreeIds(db, root.id);
    const live = liveRunsIn(db, taskIds);
    if (live.length > 0) {
      throw new CaptainError(
        'forbidden',
        `${live.length} run(s) in this subtree are still active`,
        'stop them first (--stop-runs)',
        { runs: live },
      );
    }
    const runs = runsOfTasks(db, taskIds);
    const runIds = runs.map((r) => r.id);
    const tasksJson = JSON.stringify(taskIds);
    const runsJson = JSON.stringify(runIds);
    const IN = (param: string) => `IN (SELECT value FROM json_each(${param}))`;

    for (const r of runsOutside(db, runsJson, tasksJson)) {
      writeRun(db, r.id, { resumedFrom: null });
      tx.emit({
        type: 'run.updated',
        entity: 'run',
        entityId: r.id,
        payload: { before: { resumedFrom: r.resumedFrom }, after: { resumedFrom: null } },
      });
    }

    const askIds = db
      .prepare(`SELECT id FROM asks WHERE task_id ${IN('@t')} OR run_id ${IN('@r')}`)
      .pluck()
      .all({ t: tasksJson, r: runsJson })
      .filter((x): x is string => typeof x === 'string');
    const asksJson = JSON.stringify(askIds);
    const subIds = db
      .prepare(`SELECT id FROM subscriptions WHERE task_id ${IN('@t')}`)
      .pluck()
      .all({ t: tasksJson })
      .filter((x): x is string => typeof x === 'string');
    const subsJson = JSON.stringify(subIds);

    // An archive names its whole subtree as of then; a child moved out since survives the delete,
    // so its part of the event is kept (re-keyed to it) instead of purged with the root.
    const deleted = new Set<string>(taskIds);
    const shared: unknown[] = db
      .prepare(
        `SELECT seq, payload FROM events
         WHERE type IN ('task.archived', 'task.unarchived') AND entity = 'task' AND entity_id ${IN('?')}`,
      )
      .all(tasksJson);
    for (const row of shared) {
      const { seq, payload: raw } = row as { seq: unknown; payload: unknown };
      if (typeof seq !== 'number' || typeof raw !== 'string') continue;
      const payload: unknown = JSON.parse(raw);
      if (typeof payload !== 'object' || payload === null) continue;
      const ids: unknown = (payload as Record<string, unknown>)['ids'];
      const kept = (Array.isArray(ids) ? ids : []).filter(
        (id): id is string => typeof id === 'string' && !deleted.has(id),
      );
      const first = kept[0];
      if (first === undefined) continue;
      db.prepare('UPDATE events SET entity_id = ?, payload = ? WHERE seq = ?').run(
        first,
        JSON.stringify({ ...payload, ids: kept }),
        seq,
      );
    }

    const eventsPurged = db
      .prepare(
        `DELETE FROM events WHERE
         (entity = 'task' AND entity_id ${IN('@t')} AND type NOT LIKE 'comment.%')
      OR (entity = 'run' AND entity_id ${IN('@r')})
      OR (entity = 'ask' AND entity_id ${IN('@a')})
      OR (entity = 'subscription' AND entity_id ${IN('@s')})
      OR (type = 'task.deps_changed' AND (
            coalesce(json_extract(payload, '$.added.blockerId'), json_extract(payload, '$.removed.blockerId')) ${IN('@t')}
         OR coalesce(json_extract(payload, '$.added.blockedId'), json_extract(payload, '$.removed.blockedId')) ${IN('@t')}))`,
      )
      .run({ t: tasksJson, r: runsJson, a: asksJson, s: subsJson }).changes;

    db.prepare(`DELETE FROM asks WHERE id ${IN('?')}`).run(asksJson);
    db.prepare(`DELETE FROM subscriptions WHERE id ${IN('?')}`).run(subsJson);
    db.prepare(`DELETE FROM task_deps WHERE blocker_id ${IN('@t')} OR blocked_id ${IN('@t')}`).run({
      t: tasksJson,
    });
    // Tasks point at their runs (leader, picked) and runs at their tasks: break one side first.
    db.prepare(
      `UPDATE tasks SET leader_run_id = NULL, picked_run_id = NULL WHERE id ${IN('?')}`,
    ).run(tasksJson);
    const worktrees = worktreesOf(db, taskIds)
      .filter((w) => w.removedAt === null)
      .map((w) => w.path);
    db.prepare(`DELETE FROM worktrees WHERE task_id ${IN('?')}`).run(tasksJson);
    db.prepare(`DELETE FROM verdicts WHERE task_id ${IN('?')}`).run(tasksJson);
    // Comment threads stay (orphaned, §5.5), and so do their events (kept by the purge above); the
    // prose has nothing left to describe.
    db.prepare(`DELETE FROM plans WHERE task_id ${IN('?')}`).run(tasksJson);
    db.prepare(`DELETE FROM task_commits WHERE task_id ${IN('?')}`).run(tasksJson);
    db.prepare(`DELETE FROM runs WHERE id ${IN('?')}`).run(runsJson);
    db.prepare(`DELETE FROM tasks WHERE id ${IN('?')}`).run(tasksJson);

    const logPaths = runs.map((r) => r.logPath);
    // Worktrees go before their branches: git refuses to delete a branch a worktree has checked out.
    const items: CleanupItem[] = [
      ...logPaths.map((target) => ({ kind: 'file' as const, target, done: false })),
      ...worktrees.map((target) => ({ kind: 'worktree' as const, target, done: false })),
      ...(p.deleteBranches ?? []).map((target) => ({
        kind: 'branch' as const,
        target,
        done: false,
      })),
    ];
    let cleanupJobId: CleanupJobId | null = null;
    if (items.length > 0) {
      cleanupJobId = CleanupJobIdSchema.parse(tx.newId('cleanupJob'));
      insertJob(db, { id: cleanupJobId, createdAt: ctx.now, items, state: 'pending' });
    }
    const result: DeleteResult = {
      root: { id: root.id, title: root.title },
      tasks: taskIds.length,
      runs: runIds.length,
      asks: askIds.length,
      eventsPurged,
      logPaths,
      worktrees,
      cleanupJobId,
    };
    tx.emit({
      type: 'task.deleted',
      entity: 'task',
      entityId: root.id,
      payload: {
        title: root.title,
        tasks: result.tasks,
        runs: result.runs,
        asks: result.asks,
        eventsPurged,
      },
    });
    return result;
  },
);

/** Surviving runs that were resumed from a run being deleted. */
function runsOutside(db: Db, runsJson: string, tasksJson: string) {
  return selectRuns(
    db,
    `WHERE resumed_from IN (SELECT value FROM json_each(?))
       AND (task_id IS NULL OR task_id NOT IN (SELECT value FROM json_each(?)))`,
    [runsJson, tasksJson],
  );
}
