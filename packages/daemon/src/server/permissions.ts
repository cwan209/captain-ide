import { CaptainError, type MethodDef } from '@captain/protocol';
import type { Caller } from './identity.ts';

/** What a scope check needs from the task store: parents of tasks and the task of a run. */
export interface ScopeLookup {
  /** Full task id and its parent; throws not_found for an unknown ref. */
  task(ref: string): { id: string; parentId: string | null };
  /** The task a run belongs to; throws not_found for an unknown ref. */
  taskOfRun(ref: string): string | null;
  /** Who an ask is routed to; throws not_found for an unknown ref. */
  routeOfAsk(ref: string): string;
  /** The task a subscription belongs to (null = a global one); throws not_found for an unknown ref. */
  taskOfWatch(ref: string): string | null;
  /** The task a comment thread is on; null when that task was deleted. */
  taskOfThread(ref: string): string | null;
}

/** Params that name a task, per method family. Run methods name a run by `id`. */
const TASK_KEYS = ['id', 'parentId', 'newParentId', 'taskId', 'blockerId', 'blockedId'] as const;

/**
 * Evaluates protocol's declarative rule for one call (§10.4).
 * - own_task: every task the call names is the caller's own task.
 * - subtree: every task the call names is the caller's task or below it.
 * - routed_to_me: the ask the call names is routed to the caller ('captain', or 'leader:<own run>').
 * External tokens are refused until they exist: refusing is the safe direction.
 */
export function authorize(
  caller: Caller,
  def: MethodDef,
  params: unknown,
  lookup: ScopeLookup,
): void {
  const scope = def.perm[caller.kind];
  if (scope === undefined) {
    throw new CaptainError('forbidden', `${caller.kind} may not call ${def.name}`);
  }
  const p: Record<string, unknown> =
    typeof params === 'object' && params !== null ? (params as Record<string, unknown>) : {};
  switch (scope) {
    case 'any':
      return;
    case 'own_run': {
      if (caller.run === null)
        throw new CaptainError('forbidden', `${def.name} is for agent runs only`);
      // Without an id the method acts on the caller's own run.
      if (p['id'] === undefined || p['id'] === caller.run.id) return;
      throw new CaptainError('forbidden', `${def.name}: a run may only act on itself`);
    }
    case 'own_task':
    case 'subtree': {
      const root = caller.run?.taskId ?? null;
      if (root === null)
        throw new CaptainError('forbidden', `${def.name}: the caller's run has no task`);
      const targets = targetsOf(def.name, p, lookup);
      // A call that names no task acts on the caller's own (ask.create) or creates a top-level
      // task (task.create), which only the user and Captain may do.
      if (targets.length === 0 && def.name === 'task.create') {
        throw new CaptainError('forbidden', `${def.name}: agents create tasks under their own`);
      }
      // Global subscriptions wake nobody but notify the user, so they are the user's and Captain's.
      if (targets.length === 0 && def.name === 'watch.add') {
        throw new CaptainError('forbidden', `${def.name}: agents subscribe a task (--task-id)`);
      }
      for (const t of targets) {
        const ok = scope === 'own_task' ? t === root : isWithin(t, root, lookup);
        if (!ok) {
          throw new CaptainError(
            'forbidden',
            `${def.name}: ${t} is outside this run's ${scope === 'own_task' ? 'task' : 'subtree'}`,
          );
        }
      }
      return;
    }
    case 'routed_to_me': {
      const ref = p['id'];
      if (typeof ref !== 'string') {
        throw new CaptainError('forbidden', `${def.name}: names no ask`);
      }
      const route = lookup.routeOfAsk(ref);
      const me = caller.kind === 'captain' ? 'captain' : `leader:${caller.run?.id ?? ''}`;
      if (caller.run === null || route !== me) {
        throw new CaptainError(
          'forbidden',
          `${def.name}: ask ${ref} is routed to ${route}, not to you`,
          'only whoever an ask is routed to may answer or hand it on',
        );
      }
      return;
    }
    case 'token':
      throw new CaptainError(
        'forbidden',
        `${def.name}: scope '${scope}' for ${caller.kind} is not enforceable yet`,
      );
  }
}

function targetsOf(method: string, p: Record<string, unknown>, lookup: ScopeLookup): string[] {
  if (method.startsWith('run.')) {
    const ref = p['id'] ?? p['taskId'];
    if (typeof ref !== 'string') return [];
    // run.start names a task; the others name a run.
    if (method === 'run.start') return [lookup.task(ref).id];
    const task = lookup.taskOfRun(ref);
    if (task === null) throw new CaptainError('forbidden', `${method}: run ${ref} has no task`);
    return [task];
  }
  if (method === 'watch.remove') {
    const ref = p['id'];
    if (typeof ref !== 'string') return [];
    const task = lookup.taskOfWatch(ref);
    if (task === null)
      throw new CaptainError('forbidden', `${method}: ${ref} is a global subscription`);
    return [task];
  }
  if (method.startsWith('comment.') && typeof p['threadId'] === 'string') {
    const task = lookup.taskOfThread(p['threadId']);
    if (task === null)
      throw new CaptainError('forbidden', `${method}: the thread's task was deleted`);
    return [task];
  }
  const out: string[] = [];
  for (const key of TASK_KEYS) {
    const ref = p[key];
    if (typeof ref === 'string') out.push(lookup.task(ref).id);
  }
  return out;
}

function isWithin(task: string, root: string, lookup: ScopeLookup): boolean {
  const seen = new Set<string>();
  let cur: string | null = task;
  while (cur !== null && !seen.has(cur)) {
    if (cur === root) return true;
    seen.add(cur);
    cur = lookup.task(cur).parentId;
  }
  return false;
}
