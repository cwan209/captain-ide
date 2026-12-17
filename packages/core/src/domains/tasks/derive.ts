import {
  isLive,
  type DisplayState,
  type RunId,
  type RunState,
  type Task,
  type TaskBadges,
  type TaskDep,
  type TaskId,
  type TaskNode,
  type VerdictBrief,
} from '@captain/protocol';

/** The slice of a run that display state depends on. */
export interface RunBrief {
  id: RunId;
  state: RunState;
}

export interface DeriveInput {
  tasks: readonly Task[];
  deps: readonly TaskDep[];
  /** The task's current run: its newest run other than verifier runs. */
  currentRun: ReadonlyMap<TaskId, RunBrief>;
  /** Open asks routed to the user, per task. */
  userAsks: ReadonlyMap<TaskId, number>;
  /** Summed run cost per task (its own runs only); absent = no cost recorded. */
  runCost?: ReadonlyMap<TaskId, { usd: number; estimate: boolean }>;
  /** Newest verdict per task; absent = never verified. */
  verdicts?: ReadonlyMap<TaskId, VerdictBrief>;
}

/** States that mean the run needs a person, shown as failed. */
const FAILED_RUN_STATES: ReadonlySet<RunState> = new Set(['errored', 'stuck', 'interrupted']);

export const runIsFailed = (r: RunBrief | undefined): boolean =>
  r !== undefined && FAILED_RUN_STATES.has(r.state);
export const runIsActive = (r: RunBrief | undefined): boolean =>
  r !== undefined && !runIsFailed(r) && (r.state === 'queued' || isLive(r.state));

/**
 * Display state (§5.2): derived, never stored. Precedence: archived, draft, the task's own final
 * intent, then its current run, then the remaining intents, then readiness.
 */
export function displayStateOf(
  task: Task,
  run: RunBrief | undefined,
  ready: boolean,
): DisplayState {
  if (task.archivedAt !== null) return 'archived';
  if (task.phase === 'draft') return 'draft';
  if (task.intent === 'done' || task.intent === 'cancelled') return task.intent;
  if (runIsFailed(run)) return 'failed';
  if (runIsActive(run)) return 'running';
  if (task.intent === 'blocked' || task.intent === 'verify') return task.intent;
  return ready ? 'ready' : 'todo';
}

/**
 * Derived fields for every task in one pass: children are indexed once and badges are summed
 * bottom-up, so the whole tree costs O(tasks + deps) instead of a subtree walk per node.
 *
 * - ready: approved, not archived, intent todo, a leaf (no unarchived children), every blocker of
 *   it and of its ancestors done, no ancestor cancelled, and no active run. It means "a scheduler may
 *   start this now"; a parent's blockers hold back its whole subtree, as batches do.
 * - badges count descendants (not the task itself), skipping archived ones unless the task is
 *   archived too; asksForUser also counts the task's own asks.
 * - wave and onCriticalPath come from schedulePositions below.
 */
export function deriveNodes(input: DeriveInput): Map<TaskId, TaskNode> {
  const byId = new Map(input.tasks.map((t) => [t.id, t]));
  const children = new Map<TaskId, Task[]>();
  for (const t of input.tasks) {
    if (t.parentId === null || !byId.has(t.parentId)) continue;
    const list = children.get(t.parentId);
    if (list === undefined) children.set(t.parentId, [t]);
    else list.push(t);
  }
  const blockers = new Map<TaskId, TaskId[]>();
  for (const d of input.deps) {
    const list = blockers.get(d.blockedId);
    if (list === undefined) blockers.set(d.blockedId, [d.blockerId]);
    else list.push(d.blockerId);
  }

  // Whether the task or an ancestor still waits on a blocker, or an ancestor was cancelled.
  const heldBack = new Map<TaskId, boolean>();
  const isHeldBack = (t: Task, seen = new Set<TaskId>()): boolean => {
    const known = heldBack.get(t.id);
    if (known !== undefined) return known;
    if (seen.has(t.id)) return true;
    seen.add(t.id);
    const parent = t.parentId === null ? undefined : byId.get(t.parentId);
    const held =
      (blockers.get(t.id) ?? []).some((b) => byId.get(b)?.intent !== 'done') ||
      (parent !== undefined && (parent.intent === 'cancelled' || isHeldBack(parent, seen)));
    heldBack.set(t.id, held);
    return held;
  };

  const visibleKids = (t: Task): Task[] =>
    (children.get(t.id) ?? []).filter((c) => t.archivedAt !== null || c.archivedAt === null);

  const positions = schedulePositions(input.tasks, input.deps);
  const out = new Map<TaskId, TaskNode>();
  const visit = (t: Task): TaskNode => {
    const done = out.get(t.id);
    if (done !== undefined) return done;
    const kids = visibleKids(t);
    const run = input.currentRun.get(t.id);
    const ready =
      t.phase === 'approved' &&
      t.archivedAt === null &&
      t.intent === 'todo' &&
      kids.length === 0 &&
      !isHeldBack(t) &&
      !runIsActive(run);
    const displayState = displayStateOf(t, run, ready);
    const badges: TaskBadges = {
      total: 0,
      done: 0,
      running: 0,
      failed: 0,
      asksForUser: input.userAsks.get(t.id) ?? 0,
      costUsd: input.runCost?.get(t.id)?.usd ?? 0,
      costIsEstimate: input.runCost?.get(t.id)?.estimate ?? false,
      ownCostUsd: input.runCost?.get(t.id)?.usd ?? 0,
    };
    for (const k of kids) {
      const n = visit(k);
      // An option node is a choice, not work: only its subtasks count.
      badges.total += (n.isOption ? 0 : 1) + n.badges.total;
      badges.done += (n.intent === 'done' ? 1 : 0) + n.badges.done;
      badges.running += (n.displayState === 'running' ? 1 : 0) + n.badges.running;
      badges.failed += (n.displayState === 'failed' ? 1 : 0) + n.badges.failed;
      badges.asksForUser += n.badges.asksForUser;
    }
    // Cost counts archived children too: hiding a subtree does not refund what it spent.
    for (const k of children.get(t.id) ?? []) {
      const n = visit(k);
      badges.costUsd += n.badges.costUsd;
      badges.costIsEstimate ||= n.badges.costIsEstimate;
    }
    const node: TaskNode = {
      ...t,
      displayState,
      ready,
      wave: positions.wave.get(t.id) ?? null,
      onCriticalPath: positions.critical.has(t.id),
      currentRunId: run?.id ?? null,
      childCount: kids.length,
      badges,
      verdict: input.verdicts?.get(t.id) ?? null,
    };
    out.set(t.id, node);
    return node;
  };
  for (const t of input.tasks) visit(t);
  return out;
}

/** Plan-time weight of a task (§5.2): S/M/L = 1/2/3; an unsized task counts as M. */
const SIZE_WEIGHT = { S: 1, M: 2, L: 3 } as const;

export interface SchedulePositions {
  /** Batch (§13, "批次"), 0-based; absent for archived or cancelled tasks and anything in a cycle. */
  wave: Map<TaskId, number>;
  /** Tasks on the remaining critical path of their top-level tree. */
  critical: Set<TaskId>;
}

/**
 * Batches and critical path over the dependency graph (§5.2, §13). A task starts no earlier than
 * its parent starts (a parent's blockers hold back its whole subtree) and no earlier than each of
 * its blockers finishes; a parent finishes when its last child does. The same recurrence gives both
 * numbers: with unit weight per leaf it is the batch, with size weights it is the time line whose
 * longest chain is the critical path.
 *
 * Done tasks keep their batch (it is plan-time information) but weigh 0 on the critical path, so
 * the path shows the remaining work the scheduler should favour. Archived and cancelled tasks drop
 * out of the graph. addDep forbids dependency cycles, but a dependency between a task and its own
 * ancestor still makes one together with the tree edges: such tasks, and everything waiting on
 * them, get no batch and are never critical.
 */
export function schedulePositions(
  tasks: readonly Task[],
  deps: readonly TaskDep[],
): SchedulePositions {
  const live = new Map(
    tasks.filter((t) => t.archivedAt === null && t.intent !== 'cancelled').map((t) => [t.id, t]),
  );
  const children = new Map<TaskId, Task[]>();
  for (const t of live.values()) {
    if (t.parentId === null || !live.has(t.parentId)) continue;
    const list = children.get(t.parentId);
    if (list === undefined) children.set(t.parentId, [t]);
    else list.push(t);
  }
  const blockers = new Map<TaskId, Task[]>();
  for (const d of deps) {
    const blocker = live.get(d.blockerId);
    if (blocker === undefined || !live.has(d.blockedId)) continue;
    const list = blockers.get(d.blockedId);
    if (list === undefined) blockers.set(d.blockedId, [blocker]);
    else list.push(blocker);
  }

  const batches = timeline(live, children, blockers, () => 1);
  const remaining = timeline(live, children, blockers, (t) =>
    t.intent === 'done' ? 0 : SIZE_WEIGHT[t.size ?? 'M'],
  );

  const wave = new Map<TaskId, number>();
  for (const t of live.values()) {
    const start = batches.start(t);
    if (start !== null) wave.set(t.id, start);
  }

  const critical = new Set<TaskId>();
  const explainStart = (t: Task): void => {
    const start = remaining.start(t);
    if (start === null || start === 0) return;
    // A blocker says more than "the parent started then", so it wins a tie.
    const blocker = (blockers.get(t.id) ?? []).find((b) => remaining.finish(b) === start);
    if (blocker !== undefined) {
      explainFinish(blocker);
      return;
    }
    const parent = t.parentId === null ? undefined : live.get(t.parentId);
    if (parent !== undefined) explainStart(parent);
  };
  const explainFinish = (t: Task): void => {
    if (critical.has(t.id)) return;
    critical.add(t.id);
    const finish = remaining.finish(t);
    const kid = (children.get(t.id) ?? []).find((c) => remaining.finish(c) === finish);
    if (kid !== undefined && finish !== remaining.start(t)) explainFinish(kid);
    else explainStart(t);
  };
  for (const t of live.values()) {
    if (t.parentId !== null && live.has(t.parentId)) continue;
    const finish = remaining.finish(t);
    if (finish !== null && finish > 0) explainFinish(t);
  }
  return { wave, critical };
}

interface Timeline {
  /** null: the task sits in, or waits on, a cycle. */
  start(t: Task): number | null;
  finish(t: Task): number | null;
}

function timeline(
  live: ReadonlyMap<TaskId, Task>,
  children: ReadonlyMap<TaskId, readonly Task[]>,
  blockers: ReadonlyMap<TaskId, readonly Task[]>,
  weight: (t: Task) => number,
): Timeline {
  const memo = new Map<string, number | null>();
  const inProgress = new Set<string>();
  const memoized = (key: string, compute: () => number | null): number | null => {
    if (memo.has(key)) return memo.get(key) ?? null;
    // Re-entering a value still being computed means a cycle: everything on the stack waits on it.
    if (inProgress.has(key)) return null;
    inProgress.add(key);
    const value = compute();
    inProgress.delete(key);
    memo.set(key, value);
    return value;
  };
  const maxOf = (values: readonly (number | null)[], floor: number): number | null => {
    let m = floor;
    for (const v of values) {
      if (v === null) return null;
      m = Math.max(m, v);
    }
    return m;
  };
  const start = (t: Task): number | null =>
    memoized(`s:${t.id}`, () => {
      const parent = t.parentId === null ? undefined : live.get(t.parentId);
      return maxOf(
        [
          ...(parent === undefined ? [] : [start(parent)]),
          ...(blockers.get(t.id) ?? []).map(finish),
        ],
        0,
      );
    });
  const finish = (t: Task): number | null =>
    memoized(`f:${t.id}`, () => {
      const s = start(t);
      if (s === null) return null;
      const kids = children.get(t.id) ?? [];
      return kids.length === 0 ? s + weight(t) : maxOf(kids.map(finish), s);
    });
  return { start, finish };
}

/**
 * Tasks that can never start because a dependency deadlocks with the tree: they sit in, or wait on,
 * a cycle of tree and dependency edges (§5.2). Archived and cancelled tasks are left out.
 */
export function deadlocked(tasks: readonly Task[], deps: readonly TaskDep[]): Set<TaskId> {
  const { wave } = schedulePositions(tasks, deps);
  return new Set(
    tasks
      .filter((t) => t.archivedAt === null && t.intent !== 'cancelled' && !wave.has(t.id))
      .map((t) => t.id),
  );
}
