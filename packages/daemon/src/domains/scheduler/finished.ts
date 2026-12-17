import type { Core } from '@captain/core';
import {
  isLive,
  TaskIdSchema,
  type Ask,
  type Event,
  type RunId,
  type TaskId,
} from '@captain/protocol';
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
   * (Mac mini 12/16: they stayed open in Needs you). So do questions agents asked about it: their
   * asker has stopped and the work is over (#177: a leader's questions outlived its done tree).
   * Questions from the person's side (Captain, the person) are left on record. When a top-level
   * task finishes, the asks of its whole tree go too.
   */
  private closeAsks(taskId: TaskId): void {
    const core = this.d.core();
    let ids: TaskId[] = [taskId];
    try {
      const { task } = core.query.tasks.get({ id: taskId });
      if (task.parentId === null) {
        ids = core.query.tasks
          .tree({ rootId: taskId, includeArchived: true })
          .nodes.map((n) => n.id);
      }
    } catch {
      // Gone already: its own asks are all there is to close.
    }
    for (const id of ids) {
      const { items } = core.query.asks.list({ taskId: id, state: 'open', limit: 200 });
      for (const ask of items) {
        if (!closesWithTask(ask, id === taskId)) continue;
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

/**
 * Which open asks a finished task takes with it. Below a finished root only agents' questions and
 * verify_fail go: a subtask's stuck or permission ask may still be live work the person must see.
 */
function closesWithTask(ask: Ask, own: boolean): boolean {
  const agentQuestion = ask.kind === 'question' && ask.author.startsWith('run:');
  if (own) {
    return (
      agentQuestion ||
      ask.kind === 'stuck' ||
      ask.kind === 'verify_fail' ||
      ask.kind === 'interrupted'
    );
  }
  return agentQuestion || ask.kind === 'verify_fail';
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
