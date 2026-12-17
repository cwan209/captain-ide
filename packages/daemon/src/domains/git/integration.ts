import type { Core } from '@captain/core';
import {
  isLive,
  isTerminal,
  shortId,
  TaskIdSchema,
  type Actor,
  type Event,
  type Run,
  type RunId,
  type RouteTo,
  type Task,
  type TaskId,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { MergeProblem, Worktrees } from './worktrees.ts';

/**
 * How often a conflicting subtask goes back to a worker before a person or leader is asked.
 * Two: one fix, and one more for a sibling that landed while the first fix was being verified.
 */
export const MAX_CONFLICT_FIXES = 2;
/** The task note that records each send-back; counting them bounds the retries across restarts. */
const CONFLICT_NOTE = 'merge conflict:';

/**
 * The worker run a conflict starts: the part of the runs domain's start request used here (git is a
 * leaf domain and may not import runs).
 */
export interface ConflictRunRequest {
  taskId: TaskId;
  role: 'worker';
  brief: string;
  model: string;
  effort?: string;
  resume?: { from: RunId; note?: string };
}

export interface IntegrationDeps {
  core(): Core;
  worktrees: Worktrees;
  bus: Bus;
  log: Logger;
  now(): string;
  /** Who answers for a task: its live leader, else the person (asks routing, §5.4). */
  routeFor(taskId: TaskId): RouteTo;
  /**
   * Starts the worker that resolves a conflict. Without it a conflict only becomes an ask (the
   * behaviour before 12/17, when a leader that may not write code got a stuck ask nobody could fix).
   */
  startRun?: (req: ConflictRunRequest, actor: Actor) => Promise<Run>;
  /** Model for a task that names none and has no earlier worker. */
  defaultModel?: string;
  /** How long to wait for a finished task's worker to stop before resuming its session. */
  stopWaitMs?: number;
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
      void this.onProblem(p);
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

  /**
   * A done subtask whose branch conflicts with its parent's goes back to a worker, which merges the
   * parent's branch into its own, resolves, and hands it over again (Luke 12/17: workers fix
   * conflicts, they don't stop at them). Verification runs again on the result, and the next finish
   * merges it. Anything else, or a conflict that keeps coming back, is an ask.
   */
  private async onProblem(p: MergeProblem): Promise<void> {
    if (p.conflicts.length > 0 && this.d.startRun !== undefined) {
      try {
        if (await this.sendBack(p, this.d.startRun)) return;
      } catch (err) {
        this.d.log.warn('could not send a conflicting task back to a worker', {
          task: p.taskId,
          ...errorFields(err),
        });
      }
    }
    try {
      this.ask(p);
    } catch (err) {
      this.d.log.error('could not report a merge problem', { task: p.taskId, ...errorFields(err) });
    }
  }

  private async sendBack(
    p: MergeProblem,
    startRun: (req: ConflictRunRequest, actor: Actor) => Promise<Run>,
  ): Promise<boolean> {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: p.taskId });
    if (task.intent !== 'done' || task.archivedAt !== null) return false;
    const tries = this.conflictFixes(task.id);
    if (tries >= MAX_CONFLICT_FIXES) return false;

    const files = p.conflicts.join(', ');
    const ctx = { actor: 'system' as const, now: this.d.now() };
    const logged = core.cmd.tasks.log(ctx, {
      id: task.id,
      kind: 'note',
      text: `${CONFLICT_NOTE} ${p.branch} does not merge into ${p.into} (${files}); sent back to a worker to resolve (${tries + 1} of ${MAX_CONFLICT_FIXES})`,
    });
    const reopened = core.cmd.tasks.update(ctx, {
      id: task.id,
      expectVersion: task.version,
      patch: { intent: 'todo' },
    });
    this.d.bus.emit('core.events', [...logged.events, ...reopened.events]);

    const note = conflictNote(task, p);
    const prev = await this.stoppedWorker(task.id);
    const model = task.model ?? prev?.model ?? this.d.defaultModel;
    if (model === undefined) throw new Error('no model for the worker');
    const effort = task.effort ?? undefined;
    const base = {
      taskId: task.id,
      role: 'worker' as const,
      model,
      ...(effort === undefined ? {} : { effort }),
    };
    let run: Run | null = null;
    if (prev !== null && prev.sessionRef !== null) {
      // Its own session knows the work: resuming it costs less than a fresh read of the task.
      try {
        run = await startRun({ ...base, brief: note, resume: { from: prev.id, note } }, 'system');
      } catch (err) {
        this.d.log.warn('could not resume the worker; starting a fresh one', {
          task: task.id,
          run: prev.id,
          ...errorFields(err),
        });
      }
    }
    run ??= await startRun(
      { ...base, brief: `${core.query.tasks.brief({ id: task.id }).brief}\n\n${note}` },
      'system',
    );
    this.d.log.info('conflicting subtask sent back to a worker', {
      task: task.id,
      into: p.into,
      run: run.id,
      conflicts: p.conflicts,
    });
    return true;
  }

  private conflictFixes(taskId: TaskId): number {
    return this.d
      .core()
      .query.tasks.history({ id: taskId, limit: 500 })
      .items.filter((i) => i.type === 'task.logged' && i.text.startsWith(`note: ${CONFLICT_NOTE}`))
      .length;
  }

  /**
   * The task's newest worker, once it has stopped: FinishedTasks stops it when the task becomes
   * done, which is the same moment the merge is tried, and a session can't be reopened while live.
   */
  private async stoppedWorker(taskId: TaskId): Promise<Run | null> {
    const newest = (): Run | null =>
      this.d
        .core()
        .query.runs.list({ taskId, limit: 50 })
        .items.find((r) => r.role === 'worker') ?? null;
    const end = Date.now() + (this.d.stopWaitMs ?? 15_000);
    let run = newest();
    while (run !== null && isLive(run.state) && Date.now() < end) {
      await new Promise((r) => setTimeout(r, 200));
      run = newest();
    }
    return run !== null && isLive(run.state) ? null : run;
  }

  private ask(p: MergeProblem): void {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: p.taskId });
    const what =
      p.conflicts.length > 0
        ? `conflicts in ${p.conflicts.join(', ')}`
        : `git said: ${p.detail.slice(0, 500)}`;
    const tried = this.conflictFixes(p.taskId);
    const after = tried > 0 ? ` A worker already tried to resolve it ${tried} time(s).` : '';
    const out = core.cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      {
        kind: 'stuck',
        taskId: p.taskId,
        routeTo: this.d.routeFor(p.taskId),
        body: `"${task.title}" does not merge into ${p.into} (branch ${p.branch}): ${what}.${after} Tasks cut from ${p.into} now will not have this work. Restart its worker with what to keep (\`capi run start ${shortId(p.taskId)}\` after reopening it), or resolve it by hand; it merges on the next finish.`,
      },
    );
    this.d.bus.emit('core.events', out.events);
  }
}

/** What the worker is told: the conflict, and that resolving it is its job. */
function conflictNote(task: Task, p: MergeProblem): string {
  return [
    `[captain] Task ${shortId(task.id)} "${task.title}" was done, but its branch ${p.branch} no longer merges into its parent's branch ${p.into}: other work landed there first. Conflicts in: ${p.conflicts.join(', ')}. The task is open again; resolving this is your job.`,
    `1. In this directory run \`git merge ${p.into}\`.`,
    `2. Fix every conflicted file so both sides' work survives (see what landed with \`git log ${p.branch}..${p.into}\` and \`git diff ${p.branch}...${p.into}\`), remove the markers, \`git add\` the files and \`git commit --no-edit\`. Never \`git merge --abort\` and leave it.`,
    `3. Run the task's checks again, log evidence, and hand it over: \`capi task set ${task.id} --intent verify --expect-version <version from capi task get>\`. It is verified again and merged when it is done.`,
    'Ask (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.',
  ].join('\n');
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
