import type { Core, CommandOutput, Ctx } from '@captain/core';
import {
  CaptainError,
  isLive,
  RunIdSchema,
  shortId,
  type CallerKind,
  type Ask,
  type ParsedParamsOf,
  type RouteTo,
  type Origin,
  type Run,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { RunsService } from '../runs/index.ts';

/** Who is asking: the server's caller, reduced to what routing needs. */
export interface Asker {
  kind: CallerKind;
  run: Run | null;
}

export interface AsksServiceDeps {
  core(): Core;
  runs(): RunsService;
  bus: Bus;
  log: Logger;
}

/**
 * Needs-you use cases (§5.4): who an ask goes to, and telling the agents involved. A worker's
 * question goes to the live leader of its tree; a leader that can't answer hands it to the user.
 * Answers go back to the asking run as a message, because the agent is waiting for them.
 */
export class AsksService {
  private readonly d: AsksServiceDeps;
  private off: (() => void) | null = null;

  constructor(deps: AsksServiceDeps) {
    this.d = deps;
  }

  /**
   * Tell the agent an ask is routed to, whoever made or moved the ask. The daemon's own domains
   * write asks straight to core (verify_fail, merge problems), so hooking only ask.create and
   * ask.route here left them unseen: a root's verify_fail routed to its leader never reached it
   * and the person was asked instead (Mac mini 12/17).
   */
  start(): void {
    if (this.off !== null) return;
    this.off = this.d.bus.on('core.events', (events) => {
      for (const e of events) {
        if (e.entity !== 'ask' || (e.type !== 'ask.created' && e.type !== 'ask.routed')) continue;
        let ask: Ask;
        try {
          ask = this.d.core().query.asks.get(e.entityId).ask;
        } catch {
          continue;
        }
        if (ask.state === 'open') this.notifyRoute(ask);
      }
    });
  }

  stop(): void {
    this.off?.();
    this.off = null;
  }

  private publish<R>(out: CommandOutput<R>, ctx: Ctx): R {
    if (ctx.dryRun !== true && out.events.length > 0) this.d.bus.emit('core.events', out.events);
    return out.result;
  }

  /** The leader nearest above a task: a live leader run on the task itself or an ancestor. */
  leaderFor(taskId: string): Run | null {
    const core = this.d.core();
    const leaders = core.query.runs.active().filter((r) => r.role === 'leader' && isLive(r.state));
    if (leaders.length === 0) return null;
    const seen = new Set<string>();
    let cur: string | null = taskId;
    while (cur !== null && !seen.has(cur)) {
      seen.add(cur);
      const here = leaders.find((r) => r.taskId === cur);
      if (here !== undefined) return core.query.runs.get({ id: here.id }).run;
      cur = core.query.tasks.get({ id: cur }).task.parentId;
    }
    return null;
  }

  /** Default route for an ask the caller did not route: workers and verifiers ask their leader. */
  defaultRoute(caller: Asker, taskId: string | null): RouteTo {
    if (caller.run === null || (caller.kind !== 'worker' && caller.kind !== 'verifier')) {
      return 'user';
    }
    const task = taskId ?? caller.run.taskId;
    if (task === null) return 'user';
    const leader = this.leaderFor(task);
    return leader === null ? 'user' : `leader:${leader.id}`;
  }

  create(caller: Asker, ctx: Ctx, p: ParsedParamsOf<'ask.create'>): { ask: Ask } {
    const taskId = p.taskId ?? caller.run?.taskId ?? undefined;
    const routeTo = p.routeTo ?? this.defaultRoute(caller, taskId ?? null);
    const out = this.publish(
      this.d.core().cmd.asks.create(ctx, {
        body: p.body,
        taskId,
        routeTo,
        ...(caller.run === null ? {} : { runId: caller.run.id }),
      }),
      ctx,
    );
    return out;
  }

  answer(ctx: Ctx, p: ParsedParamsOf<'ask.answer'>): { ask: Ask } {
    const out = this.publish(this.d.core().cmd.asks.answer(ctx, p), ctx);
    // A plan review's answer is a send back: PlanReviews tells Captain, with what to do next.
    if (ctx.dryRun !== true && out.ask.kind !== 'plan_review') {
      // Captain's run changes with every resume and checkpoint; its answer goes to whichever
      // Captain is running now, not the run that asked (that one has usually ended).
      const target =
        out.ask.author === 'captain'
          ? (this.d
              .core()
              .query.runs.active()
              .find((r) => r.role === 'captain')?.id ?? null)
          : out.ask.runId;
      // The person's answer reaches the agent as the person's own words (#132); a leader's or
      // Captain's stays relayed, so it can't grant what only the person can.
      if (ctx.actor === 'user')
        this.tellRun(target, `Answer to your question ${shortId(out.ask.id)}:\n${p.text}`, 'user');
      else
        this.tellRun(
          target,
          `[Captain] Answer to your question ${shortId(out.ask.id)} from ${ctx.actor}:\n${p.text}`,
        );
    }
    return out;
  }

  decide(ctx: Ctx, p: ParsedParamsOf<'ask.decide'>): { ask: Ask } {
    const ask = this.d.core().query.asks.get(p.id).ask;
    if (
      ask.kind === 'permission' &&
      ask.state === 'open' &&
      !this.d.runs().isAwaitingApproval(ask.id)
    ) {
      throw new CaptainError(
        'conflict',
        `the agent is no longer waiting for a decision on ${shortId(ask.id)}`,
        "answer the dialog in the run's terminal (take it over), or stop the run",
      );
    }
    return this.publish(this.d.core().cmd.asks.decide(ctx, p), ctx);
  }

  route(ctx: Ctx, p: ParsedParamsOf<'ask.route'>): { ask: Ask } {
    return this.publish(this.d.core().cmd.asks.route(ctx, p), ctx);
  }

  /** An agent an ask is routed to learns about it now, instead of polling the inbox. */
  private notifyRoute(ask: Ask): void {
    let target: Run['id'] | null = null;
    if (ask.routeTo.startsWith('leader:')) {
      const id = RunIdSchema.safeParse(ask.routeTo.slice('leader:'.length));
      if (id.success) target = id.data;
    } else if (ask.routeTo === 'captain') {
      target =
        this.d
          .core()
          .query.runs.active()
          .find((r) => r.role === 'captain')?.id ?? null;
    }
    if (target === null) return;
    const from = ask.runId === null ? ask.author : `run ${shortId(ask.runId)}`;
    const task = ask.taskId === null ? '' : ` on task ${shortId(ask.taskId)}`;
    this.tellRun(
      target,
      [
        `[Captain] Question ${shortId(ask.id)} for you from ${from}${task}:`,
        ask.body,
        '',
        `Answer: capi ask answer ${shortId(ask.id)} --text "..."`,
        `Can't answer it: capi ask route ${shortId(ask.id)} --route-to user`,
      ].join('\n'),
    );
  }

  private tellRun(runId: Run['id'] | null, text: string, origin: Origin = 'system'): void {
    if (runId === null) return;
    const runs = this.d.runs();
    let run: Run;
    try {
      run = runs.get(runId);
    } catch {
      return;
    }
    if (!isLive(run.state) && run.state !== 'queued') return;
    runs.sendToRun(run.id, text, origin).catch((err: unknown) => {
      this.d.log.warn('could not tell a run about an ask', { runId, ...errorFields(err) });
    });
  }
}
