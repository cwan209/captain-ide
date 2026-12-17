import type { Run, TaskId, TaskIntent, TaskNode } from '@captain/protocol';

/**
 * Progress in this task's tree is someone else's to follow: a draft tree (only plan checkers run
 * there, and their result comes as its own message) or an approved tree with subtasks that a leader
 * or the scheduler drives, or a one-step plan the scheduler runs. Every worker exit, verify and subtask done there woke Captain for a turn
 * that said "nothing for me to do", 13 times in one tree (M4 acceptance, 12/17).
 */
export function quietTree(
  nodes: ReadonlyMap<TaskId, TaskNode>,
  taskId: TaskId,
  schedulerOn: boolean,
  approvedFromDraft: (id: TaskId) => boolean = () => false,
): boolean {
  let root = nodes.get(taskId);
  const seen = new Set<TaskId>();
  while (root !== undefined && root.parentId !== null && !seen.has(root.id)) {
    seen.add(root.id);
    root = nodes.get(root.parentId);
  }
  if (root === undefined) return false;
  if (root.phase === 'draft') return true;
  const top = root.id;
  const hasSubtasks = [...nodes.values()].some(
    (n) => n.parentId === top && n.archivedAt === null && n.intent !== 'cancelled',
  );
  if (hasSubtasks) return root.leaderRunId !== null || schedulerOn;
  // A one-step plan (^b c, y y) is run by the scheduler like a subtask (§13): same noise, r2 12/17.
  return schedulerOn && approvedFromDraft(top);
}

/** Signals of a run killed before it ever ran (runs/service.ts, runs/reconciler.ts). */
const NEVER_RAN: ReadonlySet<string> = new Set(['spawn_failed', 'reconciler:never_started']);

/**
 * A run that ended the way runs end when their work is over or the daemon replaced it, so nobody
 * needs Captain to act: killed by a stop (the person's, or a restart after a lost trust dialog), a
 * verifier or plan checker that exited (its verdict or findings carry the outcome), a worker or
 * leader that exited with its task handed over or finished. A worker or leader that left with its
 * task still open, a spawn that failed or an interrupted run is news.
 */
export function routineEnd(
  run: Pick<Run, 'state' | 'lastSignal' | 'role'>,
  taskIntent: TaskIntent | null,
): boolean {
  if (run.state === 'killed') return !NEVER_RAN.has(run.lastSignal ?? '');
  if (run.state !== 'exited') return false;
  if (run.role === 'verifier') return true;
  return taskIntent === 'verify' || taskIntent === 'done' || taskIntent === 'cancelled';
}
