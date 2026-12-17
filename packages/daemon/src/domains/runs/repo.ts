import type {
  CleanupJob,
  Core,
  CommandOutput,
  CreateRunParams,
  Ctx,
  RunRecord,
  UsageParams,
} from '@captain/core';
import {
  CaptainError,
  type Actor,
  type Ask,
  type AskKind,
  type ParsedParamsOf,
  type ResultOf,
  type Run,
  type RunId,
  type RunState,
  type Confidence,
  type Task,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';

/**
 * The runs domain's door into core: every write is a core command (one transaction = state +
 * events), and every command's events are published on the bus afterwards (§4.6).
 */
export class RunRepo {
  private readonly core: Core;
  private readonly bus: Bus;
  private readonly now: () => string;

  constructor(core: Core, bus: Bus, now: () => string) {
    this.core = core;
    this.bus = bus;
    this.now = now;
  }

  private ctx(actor: Actor = 'system'): Ctx {
    return { actor, now: this.now() };
  }

  private publish<R>(out: CommandOutput<R>): R {
    if (out.events.length > 0) this.bus.emit('core.events', out.events);
    return out.result;
  }

  private changed(rec: RunRecord): RunRecord {
    this.bus.emit('run.changed', this.core.query.runs.get({ id: rec.id }).run);
    return rec;
  }

  create(p: CreateRunParams, actor: Actor): RunRecord {
    return this.changed(this.publish(this.core.cmd.runs.create(this.ctx(actor), p)).run);
  }

  started(p: Parameters<Core['cmd']['runs']['started']>[1]): RunRecord {
    return this.changed(this.publish(this.core.cmd.runs.started(this.ctx(), p)).run);
  }

  /** A legal transition, or null when the table forbids it (a late hook must not move a run back). */
  transition(
    id: RunId,
    to: RunState,
    confidence: Confidence,
    signal?: string,
    exitCode?: number | null,
  ): RunRecord | null {
    try {
      const out = this.core.cmd.runs.transition(this.ctx(), {
        id,
        to,
        confidence,
        ...(signal === undefined ? {} : { signal }),
        ...(exitCode === undefined ? {} : { exitCode }),
      });
      return this.changed(this.publish(out).run);
    } catch (err) {
      if (err instanceof CaptainError && err.code === 'conflict') return null;
      throw err;
    }
  }

  touch(id: RunId, p: { signal?: string; outputAt?: string }): void {
    this.core.cmd.runs.touch(this.ctx(), { id, ...p });
  }

  usage(p: UsageParams): void {
    this.changed(this.publish(this.core.cmd.runs.usage(this.ctx(), p)).run);
  }

  update(p: Parameters<Core['cmd']['runs']['update']>[1], actor: Actor = 'system'): RunRecord {
    return this.changed(this.publish(this.core.cmd.runs.update(this.ctx(actor), p)).run);
  }

  /** Internal row (pids, token): daemon only. */
  record(ref: string): RunRecord {
    return this.core.query.runs.record(ref);
  }

  get(ref: string): Run {
    return this.core.query.runs.get({ id: ref }).run;
  }

  list(p: ParsedParamsOf<'run.list'>): ResultOf<'run.list'> {
    return this.core.query.runs.list(p);
  }

  active(): RunRecord[] {
    return this.core.query.runs.active();
  }

  /** Is there a row for this run id (any state)? */
  exists(id: string): boolean {
    // Exact ids only: a record lookup also resolves short prefixes.
    try {
      return this.core.query.runs.record(id).id === id;
    } catch {
      return false;
    }
  }

  task(id: string): Task {
    return this.core.query.tasks.get({ id }).task;
  }

  byToken(token: string): RunRecord | null {
    return this.core.query.runs.byToken(token);
  }

  ask(p: {
    body: string;
    kind: AskKind;
    runId: RunId;
    taskId: string | null;
    requestId?: string;
  }): Ask {
    return this.publish(
      this.core.cmd.asks.create(this.ctx(), {
        body: p.body,
        kind: p.kind,
        runId: p.runId,
        ...(p.taskId === null ? {} : { taskId: p.taskId }),
        ...(p.requestId === undefined ? {} : { requestId: p.requestId }),
      }),
    ).ask;
  }

  getAsk(id: string): Ask {
    return this.core.query.asks.get(id).ask;
  }

  openPermission(runId: RunId, requestId: string): Ask | null {
    return this.core.query.asks.openPermission({ runId, requestId });
  }

  openPermissionsOfRun(runId: RunId): { ask: Ask; requestId: string | null }[] {
    return this.core.query.asks.openPermissionsOfRun(runId);
  }

  openStuckOfRun(runId: RunId): Ask[] {
    return this.core.query.asks.openStuckOfRun(runId);
  }

  openOfRun(runId: RunId): Ask[] {
    return this.core.query.asks.openOfRun(runId);
  }

  dismissAsk(id: string, reason: string): void {
    this.publish(this.core.cmd.asks.dismiss(this.ctx(), { id, reason }));
  }

  /** Asks routed to a leader that ended go to the user, so nothing waits on a dead run (§5.4). */
  rerouteFromLeader(runId: RunId): void {
    this.publish(
      this.core.cmd.asks.reroute(this.ctx(), {
        from: `leader:${runId}`,
        to: 'user',
        reason: `leader run ${runId} ended`,
      }),
    );
  }

  /** A leader resumed after a restart keeps the asks routed to the run it carries on (§7.5). */
  rerouteLeader(from: RunId, to: RunId): void {
    this.publish(
      this.core.cmd.asks.reroute(this.ctx(), {
        from: `leader:${from}`,
        to: `leader:${to}`,
        reason: `leader run ${from} resumed as ${to}`,
      }),
    );
  }

  /** Cleanup jobs left by task.delete (§5.9): files are removed after the delete commits. */
  pendingCleanups(): CleanupJob[] {
    return this.core.query.cleanup.pending();
  }

  reportCleanup(id: string, results: readonly { target: string; error?: string }[]): CleanupJob {
    return this.core.cmd.cleanup.report(this.ctx(), { id, results }).result.job;
  }
}
