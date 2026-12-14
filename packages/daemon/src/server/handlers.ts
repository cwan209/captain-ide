import {
  CaptainError,
  METHOD_NAMES,
  idMatches,
  METHODS,
  PROTOCOL_VERSION,
  type CallOptions,
  type DaemonPhase,
  type MethodName,
  type ParsedParamsOf,
  type ResultOf,
} from '@captain/protocol';
import type { RunsService } from '../domains/runs/index.ts';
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
 * Methods with no handler yet, each waiting on another line of work. The handler-table test keeps
 * this list exact, so a method can't silently stay unimplemented or be implemented twice.
 */
export const PENDING_ON_CORE: readonly MethodName[] = METHOD_NAMES.filter(
  (m) =>
    m.startsWith('task.') ||
    m.startsWith('ask.') ||
    m.startsWith('events.') ||
    m === 'run.start' ||
    m === 'run.heartbeat' ||
    // Added by line D (ui); line B wires it to the Supervisor's take-over flag.
    m === 'run.takeover',
);

export interface HandlerDeps {
  runs: RunsService;
  status(): {
    buildHash: string;
    daemonEpoch: number;
    phase: DaemonPhase;
    pid: number;
    startedAt: string;
  };
}

/** Method name → domain service call (§4.6). Thin: parsing, auth and result checks live in dispatch. */
export function createHandlers(d: HandlerDeps): Handlers {
  return {
    'system.status': () => {
      const s = d.status();
      return { protocol: PROTOCOL_VERSION, ...s, liveRuns: d.runs.list({ live: true }).length };
    },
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
    'run.signal': (p, { caller }) => {
      if (caller.run === null)
        throw new CaptainError('forbidden', 'run.signal is for agent runs only');
      d.runs.ingestHook(caller.run.id, p.event, p.payload, p.at);
      return {};
    },
    'run.send': async (p, { caller }) => ({
      outcome: await d.runs.sendToRun(p.id, p.text, caller.kind === 'user' ? 'user' : 'agent'),
    }),
    'run.stop': async (p) => ({
      run: await d.runs.stopRun(p.id, p.force === undefined ? {} : { force: p.force }),
    }),
    'run.get': (p) => ({ run: d.runs.get(p.id) }),
    'run.list': (p) => {
      let items = d.runs.list({
        ...(p.live === undefined ? {} : { live: p.live }),
        ...(p.states === undefined ? {} : { states: p.states }),
      });
      if (p.taskId !== undefined) {
        const ref = p.taskId;
        items = items.filter(
          (r) => r.taskId !== null && (r.taskId === ref || idMatches(r.taskId, ref)),
        );
      }
      return { items: items.slice(0, p.limit ?? 50), nextCursor: null };
    },
    'run.screen': (p) => d.runs.screen(p.id, p.lines),
  };
}
