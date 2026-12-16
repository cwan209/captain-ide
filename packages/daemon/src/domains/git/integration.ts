import type { Core } from '@captain/core';
import {
  isTerminal,
  shortId,
  TaskIdSchema,
  type Event,
  type Run,
  type RouteTo,
  type TaskId,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { MergeProblem, Worktrees } from './worktrees.ts';

export interface IntegrationDeps {
  core(): Core;
  worktrees: Worktrees;
  bus: Bus;
  log: Logger;
  now(): string;
  /** Who answers for a task: its live leader, else the person (asks routing, §5.4). */
  routeFor(taskId: TaskId): RouteTo;
}

/**
 * Keeps each tree's integration branch current (§19.3): a subtask that becomes done is merged into
 * its parent's branch at once, so the leader's worktree shows the result and the next subtask is
 * cut from it. A run that stops or goes idle has its task's commits recorded.
 */
export class Integration {
  private readonly d: IntegrationDeps;
  private offs: (() => void)[] = [];

  constructor(deps: IntegrationDeps) {
    this.d = deps;
    deps.worktrees.onMergeProblem = (p) => {
      this.report(p);
    };
  }

  start(): void {
    if (this.offs.length > 0) return;
    this.offs.push(
      this.d.bus.on('core.events', (events) => {
        const parents = new Set<TaskId>();
        for (const id of finished(events)) {
          const parentId = this.d.core().query.tasks.get({ id }).task.parentId;
          if (parentId !== null) parents.add(parentId);
        }
        for (const parentId of parents) {
          void this.d.worktrees.integrate(parentId).catch((err: unknown) => {
            this.d.log.error('merging into a parent branch failed', {
              task: parentId,
              ...errorFields(err),
            });
          });
        }
      }),
      this.d.bus.on('run.changed', (run) => {
        this.onRunChanged(run);
      }),
    );
  }

  stop(): void {
    for (const off of this.offs) off();
    this.offs = [];
  }

  private onRunChanged(run: Run): void {
    if (run.taskId === null || (run.state !== 'idle' && !isTerminal(run.state))) return;
    const taskId = run.taskId;
    void this.d.worktrees.scanCommits(taskId, run.id).catch((err: unknown) => {
      this.d.log.warn('could not scan a task’s commits', { task: taskId, ...errorFields(err) });
    });
  }

  private report(p: MergeProblem): void {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: p.taskId });
    const what =
      p.conflicts.length > 0
        ? `conflicts in ${p.conflicts.join(', ')}`
        : `git said: ${p.detail.slice(0, 500)}`;
    const out = core.cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      {
        kind: 'stuck',
        taskId: p.taskId,
        routeTo: this.d.routeFor(p.taskId),
        body: `"${task.title}" is done but its branch ${p.branch} does not merge into ${p.into}: ${what}. Tasks cut from ${p.into} now will not have this work. Resolve it in a worker on ${shortId(p.parentId)} (or reopen ${shortId(p.taskId)} to rebase), then it merges on the next finish.`,
      },
    );
    this.d.bus.emit('core.events', out.events);
  }
}

/** Tasks that just became done (the payload holds only the changed fields). */
function finished(events: readonly Event[]): TaskId[] {
  const out: TaskId[] = [];
  for (const e of events) {
    if (e.type !== 'task.updated') continue;
    const after = e.payload['after'];
    if (typeof after !== 'object' || after === null) continue;
    if ((after as { intent?: unknown }).intent !== 'done') continue;
    const id = TaskIdSchema.safeParse(e.entityId);
    if (id.success) out.push(id.data);
  }
  return out;
}
