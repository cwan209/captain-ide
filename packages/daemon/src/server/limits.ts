import type { Core } from '@captain/core';
import { CaptainError } from '@captain/protocol';
import type { Caller } from './identity.ts';

export interface AgentLimitValues {
  spawnsPerMinute: number;
  maxTreeDepth: number;
  maxChildrenPerAgent: number;
}

export const DEFAULT_AGENT_LIMITS: AgentLimitValues = {
  spawnsPerMinute: 6,
  maxTreeDepth: 4,
  maxChildrenPerAgent: 8,
};

/**
 * Hard limits on what agents may start or create (§10.4), so an agent that splits tasks or starts
 * runs in a loop can't eat the machine and the quota. The person is never limited.
 */
export class AgentLimits {
  readonly values: AgentLimitValues;
  private readonly spawns = new Map<string, number[]>();
  private readonly nowMs: () => number;

  constructor(values: AgentLimitValues, nowMs: () => number) {
    this.values = values;
    this.nowMs = nowMs;
  }

  /** run.start by an agent: at most spawnsPerMinute in any 60 s. Counted when allowed. */
  spawn(caller: Caller): void {
    if (caller.run === null) return;
    const now = this.nowMs();
    const recent = (this.spawns.get(caller.run.id) ?? []).filter((t) => now - t < 60_000);
    if (recent.length >= this.values.spawnsPerMinute) {
      throw new CaptainError(
        'forbidden',
        `run ${caller.run.id} started ${recent.length} runs in the last minute (limit ${this.values.spawnsPerMinute})`,
        'wait, or ask the person to start more',
        { limit: 'spawnsPerMinute' },
      );
    }
    recent.push(now);
    this.spawns.set(caller.run.id, recent);
  }

  /** task.create by an agent: the new task's depth and the agent's total of created tasks. */
  createTask(caller: Caller, parentRef: string | undefined, core: Core, draft = false): void {
    if (caller.run === null) return;
    if (parentRef !== undefined) {
      const depth = core.query.tasks.depth(parentRef) + 1;
      if (depth > this.values.maxTreeDepth) {
        throw new CaptainError(
          'forbidden',
          `a task at depth ${depth} is deeper than agents may go (limit ${this.values.maxTreeDepth})`,
          'do the work in this task, or ask the person to restructure the tree',
          { limit: 'maxTreeDepth' },
        );
      }
    }
    // Captain is one actor across all its runs and plans for the person all day: a lifetime count
    // locked it out after its eighth task ever, and one plan with options is 10-20 drafts. Drafts
    // do nothing until a person approves them, so Captain counts only approved tasks, per hour.
    // (Workers and leaders keep the lifetime count: each run is one task's worth of work.)
    if (caller.kind === 'captain' && draft) return;
    const made =
      caller.kind === 'captain'
        ? core.query.events.countApprovedCreatedSince(
            caller.actor,
            new Date(this.nowMs() - 3_600_000).toISOString(),
          )
        : core.query.events.countBy('task.created', caller.actor);
    if (made >= this.values.maxChildrenPerAgent) {
      throw new CaptainError(
        'forbidden',
        `run ${caller.run.id} already created ${made} tasks (limit ${this.values.maxChildrenPerAgent})`,
        'ask the person (capi ask) if the work really needs more tasks',
        { limit: 'maxChildrenPerAgent' },
      );
    }
  }
}
