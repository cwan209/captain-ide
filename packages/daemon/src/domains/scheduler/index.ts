import type { Core } from '@captain/core';
import {
  type Actor,
  type RunState,
  type Event,
  type Run,
  type TaskId,
  type TaskNode,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { StartRunRequest } from '../runs/index.ts';
import type { Leaders } from './leaders.ts';

export interface SchedulerConfig {
  /** Off = manual mode (§13): nothing starts unless someone starts it. */
  enabled: boolean;
  /** Worker runs busy at once (not idle), counting ones people started by hand. */
  maxWorkers: number;
  /**
   * Wait this long after the last task or run event before dispatching, so a tree built call by
   * call (task new, task block, …) is complete before its first leaf starts.
   */
  settleMs: number;
}

export interface SchedulerDeps {
  /** Leader runs for trees under way (§11); their pass runs before workers are started. */
  leaders?: Leaders;
  core(): Core;
  startRun(req: StartRunRequest, actor: Actor): Promise<Run>;
  now(): string;
  /** Model for tasks that name none (the daemon's default). */
  defaultModel: string;
  bus: Bus;
  log: Logger;
  config: SchedulerConfig;
}

/**
 * Starts ready leaves (§13). Only subtasks are dispatched: a top-level task is a card the person
 * runs, while a subtask exists because a plan split work for agents. A task is started at most
 * once: one with any earlier worker run (failed, or ended without being marked done) waits for a
 * person or its leader, so a failing task can't loop and a daemon restart can't start it twice.
 */
export class Scheduler {
  private readonly d: SchedulerDeps;
  private timer: NodeJS.Timeout | null = null;
  private off: (() => void) | null = null;
  private running: Promise<void> | null = null;
  private again = false;
  /** Tasks that failed to start, at the version they failed at: retried once they change. */
  private readonly failed = new Map<TaskId, number>();

  constructor(deps: SchedulerDeps) {
    this.d = deps;
  }

  start(): void {
    if (!this.d.config.enabled || this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      this.d.leaders?.observe(events);
      if (events.some(relevant)) this.poke();
    });
    this.poke();
  }

  stop(): void {
    this.off?.();
    this.off = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  /** Schedule a pass after the settle delay; events inside it push it back. */
  poke(): void {
    if (this.off === null) return;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.pass();
    }, this.d.config.settleMs);
    this.timer.unref();
  }

  /** One dispatch pass. Passes never overlap: a poke during one runs another right after. */
  async pass(): Promise<void> {
    if (this.running !== null) {
      this.again = true;
      return this.running;
    }
    this.running = (async () => {
      do await this.dispatch();
      while (this.takeAgain());
    })().finally(() => {
      this.running = null;
    });
    return this.running;
  }

  /** Whether a poke arrived during the pass; clears it. */
  private takeAgain(): boolean {
    const again = this.again;
    this.again = false;
    return again;
  }

  /** The tasks a pass would start now, in order (exported for tests and `--dry-run` later). */
  pick(): TaskNode[] {
    const core = this.d.core();
    const workers = core.query.runs
      .active()
      .filter((r) => r.role === 'worker' && BUSY.has(r.state)).length;
    const free = this.d.config.maxWorkers - workers;
    if (free <= 0) return [];
    return [...core.query.tasks.nodes().values()]
      .filter(
        (n) =>
          n.ready &&
          n.parentId !== null &&
          n.currentRunId === null &&
          this.failed.get(n.id) !== n.version,
      )
      .sort(priority)
      .slice(0, free);
  }

  private async dispatch(): Promise<void> {
    const core = this.d.core();
    try {
      await this.d.leaders?.pass();
    } catch (err) {
      this.d.log.error('leader pass failed', errorFields(err));
    }
    for (const task of this.pick()) {
      try {
        const effort = task.effort;
        const run = await this.d.startRun(
          {
            taskId: task.id,
            role: 'worker',
            brief: core.query.tasks.brief({ id: task.id }).brief,
            model: task.model ?? this.d.defaultModel,
            ...(effort === null ? {} : { effort }),
          },
          'system',
        );
        this.d.log.info('scheduler started a run', { task: task.id, run: run.id });
      } catch (err) {
        // A task that can't start (bad model, git failure) must not block the rest of the queue,
        // nor be retried on every event: it waits for a person, until someone changes it.
        this.failed.set(task.id, task.version);
        const fields = errorFields(err);
        this.d.log.error('scheduler could not start a task', { task: task.id, ...fields });
        try {
          const out = core.cmd.asks.create(
            { actor: 'system', now: this.d.now() },
            {
              kind: 'stuck',
              routeTo: 'user',
              taskId: task.id,
              body: `Captain could not start "${task.title}": ${err instanceof Error ? err.message : String(err)}. Fix it and change the task (or start it by hand); it will not be retried until then.`,
            },
          );
          this.d.bus.emit('core.events', out.events);
        } catch (askErr) {
          this.d.log.error('scheduler could not raise an ask', errorFields(askErr));
        }
      }
    }
  }
}

/**
 * Worker states that take a slot. An idle worker waits for input and costs nothing; a finished
 * worker sits idle until someone stops it, so counting idle ones would stall the queue for good.
 */
const BUSY: ReadonlySet<RunState> = new Set([
  'queued',
  'starting',
  'working',
  'waiting_permission',
]);

const relevant = (e: Event): boolean => e.entity === 'task' || e.type.startsWith('run.');

/** Critical path first, then earlier batch, then tree order (§13). */
function priority(a: TaskNode, b: TaskNode): number {
  if (a.onCriticalPath !== b.onCriticalPath) return a.onCriticalPath ? -1 : 1;
  const wa = a.wave ?? Number.MAX_SAFE_INTEGER;
  const wb = b.wave ?? Number.MAX_SAFE_INTEGER;
  if (wa !== wb) return wa - wb;
  return a.ord - b.ord || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}
