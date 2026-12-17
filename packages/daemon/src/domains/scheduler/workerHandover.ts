import type { Core } from '@captain/core';
import { isLive, shortId, type RunId } from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';

export interface WorkerHandoverDeps {
  core(): Core;
  bus: Bus;
  log: Logger;
  now(): string;
  sendToRun(runId: RunId, text: string): Promise<unknown>;
}

/**
 * A worker on a subtask that ends its turn with the task still todo, and nothing of its own waiting
 * on anyone, has stopped without handing the work over. Nobody hears about it: on the Mac mini
 * (12/17) a Haiku worker committed, said "done" and sat idle while the tree waited for good. So the
 * worker is reminded once; if its next turn ends the same way, whoever leads the tree is told (its
 * leader, else the person in Needs you). Once per run each, so a quiet worker can't loop.
 */
export class WorkerHandover {
  private readonly d: WorkerHandoverDeps;
  private off: (() => void) | null = null;
  private readonly reminded = new Set<RunId>();
  private readonly reported = new Set<RunId>();

  constructor(deps: WorkerHandoverDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('run.agent_event', (env) => {
      if (env.event.t !== 'turn_ended' || env.event.backgroundWork) return;
      const last = env.event.lastMessage ?? '';
      void this.onTurnEnded(env.runId, last).catch((err: unknown) => {
        this.d.log.warn('could not check a worker turn for a handover', {
          runId: env.runId,
          ...errorFields(err),
        });
      });
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  private async onTurnEnded(runId: RunId, last: string): Promise<void> {
    const core = this.d.core();
    const { run } = core.query.runs.get({ id: runId });
    if (run.role !== 'worker' || run.taskId === null || this.reported.has(run.id)) return;
    const { task } = core.query.tasks.get({ id: run.taskId });
    if (task.parentId === null || task.intent !== 'todo' || task.archivedAt !== null) return;
    // Its question is out (to its leader or the person): waiting is right.
    const waiting = core.query.asks
      .list({ taskId: task.id, state: 'open', limit: 200 })
      .items.some((a) => a.author === `run:${run.id}`);
    if (waiting) return;

    if (!this.reminded.has(run.id)) {
      this.reminded.add(run.id);
      await this.d.sendToRun(
        run.id,
        `[captain] Your turn ended and "${task.title}" is still todo. If the work is done and committed, hand it over: \`capi task set ${task.id} --intent verify --expect-version ${String(task.version)}\`. If you are stuck or need a decision, ask: \`capi ask create --task-id ${task.id} --body "…"\`. Otherwise carry on.`,
      );
      return;
    }
    this.reported.add(run.id);
    const body = `Worker ${shortId(run.id)} on "${task.title}" (${shortId(task.id)}) ended its turn twice without handing the task over or asking anything. Its last words:\n${clip(last.trim(), 800)}\nDecide: set the task to verify if the work is there (\`capi task set ${task.id} --intent verify\`), tell the worker what is missing (\`capi run send ${shortId(run.id)} --text "…"\`), or stop it.`;
    let root = task;
    while (root.parentId !== null) root = core.query.tasks.get({ id: root.parentId }).task;
    // The recorded leader, else one started by hand that the scheduler hasn't adopted yet.
    const leader = core.query.runs
      .list({ taskId: root.id, limit: 200 })
      .items.filter((r) => r.role === 'leader' && isLive(r.state))
      .sort((a, b) => (a.id === root.leaderRunId ? -1 : b.id === root.leaderRunId ? 1 : 0))[0];
    if (leader !== undefined) {
      await this.d.sendToRun(leader.id, `[captain] ${body}`);
      return;
    }
    const out = core.cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      { kind: 'stuck', taskId: task.id, runId: run.id, routeTo: 'user', body },
    );
    this.d.bus.emit('core.events', out.events);
  }
}

function clip(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}…`;
}
