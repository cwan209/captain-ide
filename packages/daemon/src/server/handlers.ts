import type { CommandOutput, Core, Ctx } from '@captain/core';
import {
  CaptainError,
  METHOD_NAMES,
  METHODS,
  PROTOCOL_VERSION,
  isTerminal,
  type CallOptions,
  type DaemonStatus,
  type MethodName,
  type ParsedParamsOf,
  type ResultOf,
  type WaitCondition,
} from '@captain/protocol';
import type { Bus } from '../bus.ts';
import { AsksService } from '../domains/asks/service.ts';
import type { CaptainService } from '../domains/captain/index.ts';
import type { RunsService } from '../domains/runs/index.ts';
import type { Logger } from '../log.ts';
import type { Caller } from './identity.ts';

export interface HandlerCtx {
  caller: Caller;
  opts: CallOptions;
}

export type Handler<M extends MethodName> = (
  params: ParsedParamsOf<M>,
  ctx: HandlerCtx,
) => Promise<ResultOf<M>> | ResultOf<M>;

export type Handlers = { [M in MethodName]?: Handler<M> };

/**
 * Methods with no handler yet. The handler-table test keeps this list exact, so a method can't
 * silently stay unimplemented or be implemented twice.
 */
export const PENDING: readonly MethodName[] = [];

export interface HandlerDeps {
  core(): Core;
  runs(): RunsService;
  captain(): CaptainService;
  bus: Bus;
  log: Logger;
  workspace: string;
  defaultModel: string;
  status(): Omit<DaemonStatus, 'protocol'>;
}

/** Method name → domain service or core call (§4.6). Parsing, auth and result checks live in dispatch. */
export function createHandlers(d: HandlerDeps): Handlers {
  const ctx = ({ caller, opts }: HandlerCtx): Ctx => ({
    actor: caller.actor,
    now: new Date().toISOString(),
    ...(opts.dryRun === undefined ? {} : { dryRun: opts.dryRun }),
    ...(opts.idempotencyKey === undefined ? {} : { idempotencyKey: opts.idempotencyKey }),
  });
  /** Core command → result, with its events published for subscribers (none for a dry run). */
  const run = <R>(out: CommandOutput<R>, h: HandlerCtx): R => {
    if (h.opts.dryRun !== true && out.events.length > 0) d.bus.emit('core.events', out.events);
    return out.result;
  };

  const asks = new AsksService({
    core: () => d.core(),
    runs: () => d.runs(),
    bus: d.bus,
    log: d.log,
  });

  return {
    'system.status': () => ({ protocol: PROTOCOL_VERSION, ...d.status() }),
    'system.whoami': (_p, { caller }) => ({
      actor: caller.actor,
      kind: caller.kind,
      runId: caller.run?.id ?? null,
      taskId: caller.run?.taskId ?? null,
      scopeRootId: null,
      allowedMethods: METHOD_NAMES.filter((m) => METHODS[m].perm[caller.kind] !== undefined),
      // Defaults until config and the orchestration limits (§10.4) exist.
      limits: { spawnsPerMinute: 6, maxTreeDepth: 4, maxChildrenPerAgent: 8 },
    }),

    'task.create': (p, h) => run(d.core().cmd.tasks.create(ctx(h), p), h),
    'task.get': (p) => d.core().query.tasks.get(p),
    'task.tree': (p) => d.core().query.tasks.tree(p),
    'task.update': (p, h) => run(d.core().cmd.tasks.update(ctx(h), p), h),
    'task.move': (p, h) => run(d.core().cmd.tasks.move(ctx(h), p), h),
    'task.addDep': (p, h) => run(d.core().cmd.tasks.addDep(ctx(h), p), h),
    'task.removeDep': (p, h) => run(d.core().cmd.tasks.removeDep(ctx(h), p), h),
    'task.log': (p, h) => run(d.core().cmd.tasks.log(ctx(h), p), h),
    'task.history': (p) => d.core().query.tasks.history(p),
    // Worktrees per task arrive with the git domain (M2), so there is nothing to remove yet.
    'task.archive': (p, h) => ({
      archived: run(d.core().cmd.tasks.archive(ctx(h), p), h).archived.length,
      worktreesRemoved: 0,
    }),
    'task.unarchive': (p, h) => ({
      restored: run(d.core().cmd.tasks.unarchive(ctx(h), p), h).restored.length,
    }),

    // §5.9: core deletes rows and purges events in one transaction; the run directories go after.
    'task.delete': async (p, h) => {
      const r = run(d.core().cmd.tasks.delete(ctx(h), { id: p.id }), h);
      const bytesFreed = await d.runs().logBytes(r.logPaths);
      if (h.opts.dryRun !== true && r.cleanupJobId !== null) {
        await d.runs().runCleanups(r.cleanupJobId);
      }
      // Worktrees, branches and PRs arrive with the git domain (M2).
      return {
        tasks: r.tasks,
        runs: r.runs,
        bytesFreed,
        dirtyWorktrees: [],
        unmergedBranches: [],
        openPrs: [],
      };
    },

    'ask.create': (p, h) => asks.create(h.caller, ctx(h), p),
    'ask.list': (p) => d.core().query.asks.list(p),
    'ask.answer': (p, h) => asks.answer(ctx(h), p),
    'ask.decide': (p, h) => asks.decide(ctx(h), p),
    'ask.route': (p, h) => asks.route(ctx(h), p),
    'ask.dismiss': (p, h) => run(d.core().cmd.asks.dismiss(ctx(h), p), h),

    'events.tail': (p) => d.core().query.events.tail(p),
    'events.wait': (p) => waitFor(d, p.any, p.timeoutMs ?? 30_000),

    'run.start': async (p, h) => {
      if (h.opts.dryRun === true)
        throw new CaptainError('validation', 'run.start has no dry run: it starts a process');
      const { task } = d.core().query.tasks.get({ id: p.taskId });
      const brief =
        p.brief ??
        [task.title, task.brief, task.acceptance === '' ? '' : `Done when:\n${task.acceptance}`]
          .filter((s) => s !== '')
          .join('\n\n');
      const effort = p.effort ?? task.effort;
      const run = await d.runs().startRun(
        {
          taskId: task.id,
          role: p.role ?? 'worker',
          brief,
          model: p.model ?? task.model ?? d.defaultModel,
          ...(effort === null ? {} : { effort }),
          cwd: d.workspace,
        },
        h.caller.actor,
      );
      return { run };
    },
    'run.signal': async (p, { caller }) => {
      if (caller.run === null)
        throw new CaptainError('forbidden', 'run.signal is for agent runs only');
      const events = d.runs().ingestHook(caller.run.id, p.event, p.payload, p.at);
      // A permission request waits here for the person's decision; its hook prints the reply.
      const approval = events.find((e) => e.t === 'needs_approval');
      if (approval === undefined) return {};
      const reply = await d.runs().awaitApproval(caller.run.id, approval.requestId);
      return reply === undefined ? {} : { reply };
    },
    'run.heartbeat': (p, { caller }) => {
      if (caller.run === null)
        throw new CaptainError('forbidden', 'run.heartbeat is for agent runs only');
      d.runs().heartbeat(caller.run.id, p.note);
      return {};
    },
    'run.send': async (p, { caller }) => ({
      outcome: await d.runs().sendToRun(p.id, p.text, caller.kind === 'user' ? 'user' : 'agent'),
    }),
    'run.stop': async (p) => ({
      run: await d.runs().stopRun(p.id, p.force === undefined ? {} : { force: p.force }),
    }),
    'run.takeover': (p, { caller }) => ({ run: d.runs().takeover(p.id, p.on, caller.actor) }),
    'run.get': (p) => ({ run: d.runs().get(p.id) }),
    'run.list': (p) => d.runs().list(p),
    'run.screen': (p) => d.runs().screen(p.id, p.lines),

    'captain.status': () => d.captain().status(),
    'captain.send': (p) => d.captain().send(p.text),
    'captain.say': (p, { caller }) => {
      if (caller.run === null) throw new CaptainError('forbidden', 'captain.say is for Captain');
      return d.captain().say(caller.run.id, p.text);
    },
    'captain.history': (p) => d.captain().history(p),
    'captain.raw': (p) => d.captain().raw(p),
    'captain.terminal': (p) => d.captain().terminal(p.on),
  };
}

/**
 * events.wait (§10.3): resolve when any condition holds, checking now and after every committed
 * batch of events; a run that ends in another state resolves as run_ended_first.
 */
function waitFor(
  d: HandlerDeps,
  any: readonly WaitCondition[],
  timeoutMs: number,
): Promise<ResultOf<'events.wait'>> {
  const core = d.core();
  const check = (): ResultOf<'events.wait'> | null => {
    const cursor = core.query.events.lastSeq();
    for (const [index, c] of any.entries()) {
      if (c.kind === 'run') {
        const { run } = core.query.runs.get({ id: c.id });
        if (c.states.includes(run.state)) return { outcome: 'met', index, cursor };
        if (isTerminal(run.state)) return { outcome: 'run_ended_first', index, cursor };
      } else {
        const ask = core.query.asks.get(c.id).ask;
        if (c.states.includes(ask.state)) return { outcome: 'met', index, cursor };
      }
    }
    return null;
  };
  const now = check();
  if (now !== null) return Promise.resolve(now);
  return new Promise((resolve) => {
    const finish = (r: ResultOf<'events.wait'>) => {
      clearTimeout(timer);
      off();
      resolve(r);
    };
    const off = d.bus.on('core.events', () => {
      const r = check();
      if (r !== null) finish(r);
    });
    const timer = setTimeout(() => {
      finish({ outcome: 'timeout', index: null, cursor: core.query.events.lastSeq() });
    }, timeoutMs);
  });
}
