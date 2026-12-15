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
 * - ready: approved, not archived, intent todo, a leaf (no unarchived children), every blocker done,
 *   and no active run. It means "a scheduler may start this now".
 * - badges count descendants (not the task itself), skipping archived ones unless the task is
 *   archived too; asksForUser also counts the task's own asks.
 * - wave and critical path arrive with the scheduler (M3): null / false until then.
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

  const visibleKids = (t: Task): Task[] =>
    (children.get(t.id) ?? []).filter((c) => t.archivedAt !== null || c.archivedAt === null);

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
      (blockers.get(t.id) ?? []).every((b) => byId.get(b)?.intent === 'done') &&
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
    };
    for (const k of kids) {
      const n = visit(k);
      badges.total += 1 + n.badges.total;
      badges.done += (n.intent === 'done' ? 1 : 0) + n.badges.done;
      badges.running += (n.displayState === 'running' ? 1 : 0) + n.badges.running;
      badges.failed += (n.displayState === 'failed' ? 1 : 0) + n.badges.failed;
      badges.asksForUser += n.badges.asksForUser;
      badges.costUsd += n.badges.costUsd;
      badges.costIsEstimate ||= n.badges.costIsEstimate;
    }
    const node: TaskNode = {
      ...t,
      displayState,
      ready,
      wave: null,
      onCriticalPath: false,
      currentRunId: run?.id ?? null,
      childCount: kids.length,
      badges,
    };
    out.set(t.id, node);
    return node;
  };
  for (const t of input.tasks) visit(t);
  return out;
}
