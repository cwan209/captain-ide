import type { Core } from '@captain/core';
import { isLive, TaskIdSchema, type Event, type RunId, type TaskId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface FinishedDeps {
  core(): Core;
  stopRun(runId: RunId): Promise<unknown>;
  bus: Bus;
  log: Logger;
}

const FINISHED = new Set(['done', 'cancelled']);

/**
 * A worker whose task is done or cancelled has nothing left to do, but Claude sits idle at its
 * prompt for good (Mac mini, 12/16): stop it, whoever finished the task. Its session stays on disk,
 * so reopening the task can resume it. Leaders and verifiers have their own lifecycles.
 */
export class FinishedTasks {
  private readonly d: FinishedDeps;
  private off: (() => void) | null = null;

  constructor(deps: FinishedDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      for (const id of finishedTasks(events)) {
        this.closeAsks(id);
        void this.stopWorkers(id);
      }
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  /**
   * A finished task's leftover stuck, verify_fail and interrupted asks have nothing left to ask
   * (Mac mini 12/16: they stayed open in Needs you). Questions are left: someone may still want the
   * answer on record.
   */
  private closeAsks(taskId: TaskId): void {
    const core = this.d.core();
    const { items } = core.query.asks.list({ taskId, state: 'open', limit: 200 });
    for (const ask of items) {
      if (ask.kind !== 'stuck' && ask.kind !== 'verify_fail' && ask.kind !== 'interrupted')
        continue;
      try {
        const out = core.cmd.asks.dismiss(
          { actor: 'system', now: new Date().toISOString() },
          { id: ask.id, reason: 'its task is finished' },
        );
        this.d.bus.emit('core.events', out.events);
      } catch (err) {
        this.d.log.warn('could not close an ask of a finished task', {
          ask: ask.id,
          ...errorFields(err),
        });
      }
    }
  }

  private async stopWorkers(taskId: TaskId): Promise<void> {
    const { items } = this.d.core().query.runs.list({ taskId, limit: 50 });
    for (const run of items) {
      if (run.role !== 'worker' || !isLive(run.state)) continue;
      try {
        await this.d.stopRun(run.id);
        this.d.log.info('stopped the worker of a finished task', { task: taskId, run: run.id });
      } catch (err) {
        this.d.log.warn('could not stop a finished task’s worker', {
          run: run.id,
          ...errorFields(err),
        });
      }
    }
  }
}

function finishedTasks(events: readonly Event[]): TaskId[] {
  const out: TaskId[] = [];
  for (const e of events) {
    if (e.type !== 'task.updated') continue;
    const intentOf = (v: unknown): unknown =>
      typeof v === 'object' && v !== null ? (v as { intent?: unknown }).intent : undefined;
    const before = intentOf(e.payload['before']);
    const after = intentOf(e.payload['after']);
    if (typeof after !== 'string' || !FINISHED.has(after) || before === after) continue;
    const id = TaskIdSchema.safeParse(e.entityId);
    if (id.success) out.push(id.data);
  }
  return out;
}
