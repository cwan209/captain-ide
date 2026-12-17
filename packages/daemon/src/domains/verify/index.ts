import type { Core } from '@captain/core';
import {
  CaptainError,
  isLive,
  isTerminal,
  shortId,
  RunIdSchema,
  TaskIdSchema,
  VerdictSchema,
  type Actor,
  type Event,
  type ResultOf,
  type RouteTo,
  type Run,
  type RunId,
  type Task,
  type TaskId,
  type Verdict,
} from '@captain/protocol';
import type { RunPolicy } from '@captain/adapters';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import type { StartRunRequest } from '../runs/index.ts';
import { shellCommand, type CommandResult, type RunCommand } from './shell.ts';

export type { CommandResult, RunCommand };

/**
 * A verifier reads, runs and judges; it never edits (§10.4, §13). No edit tools exist. Bash runs in
 * the sandbox without asking (it has to run the program to judge it), except a short list of
 * dangerous commands, and is never retried outside it. A panel that records nothing is retried
 * once. Its worktree stays writable (test runs write caches and builds); that it changed
 * nothing is checked by the daemon, not trusted: a verdict from a verifier whose worktree changed
 * is void.
 */
export const VERIFIER_POLICY: RunPolicy = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  // Nothing asks: a person approving a verifier's commands one by one defeats it (Mac mini round 2:
  // 3 of 4 verifiers asked, each for a command with `$?`). Its Bash is open inside the sandbox
  // except the dangerous list (withRoleRules); the daemon's before/after check catches any edit.
  permissionMode: 'dontAsk',
  noUserMcp: true,
};

/** The verifiers of one verification and what each has said so far. */
interface Panel {
  runs: RunId[];
  verdicts: Map<RunId, Verdict>;
  /** Verifiers that ended their turn without a verdict. */
  silent: Set<RunId>;
  /** What started them, to start them again once if they all go quiet. */
  models: string[];
  brief: string;
  /** The worktree's HEAD and status when they started: a verifier must leave it as it was. */
  before: string;
  retried: boolean;
  /**
   * Still starting the rest of the panel. Starts wait on each other (the start gate), so a fast
   * verifier can answer before its peer exists; judging then would count one verdict as the panel's.
   */
  starting: boolean;
}

type Flight = 'commands' | Panel;

/** `--verifiers haiku,sonnet` or repeated flags; else the one model asked for, else the default. */
export function verifierModels(
  model: string | undefined,
  verifiers: readonly string[] | undefined,
  fallback: string,
): string[] {
  const listed = (verifiers ?? [])
    .flatMap((v) => v.split(','))
    .map((v) => v.trim())
    .filter((v) => v.length > 0);
  if (listed.length > 0 && model !== undefined) {
    throw new CaptainError('validation', 'give either --model or --verifiers, not both');
  }
  return listed.length > 0 ? listed : [model ?? fallback];
}

export interface VerifyDeps {
  core(): Core;
  startRun(req: StartRunRequest, actor: Actor): Promise<Run>;
  sendToRun(runId: RunId, text: string): Promise<unknown>;
  stopRun(runId: RunId): Promise<unknown>;
  /** The task's worktree, created if needed (the git domain's ensure). */
  /** baseSha and repo are null for a tree without a repository (§15.2). */
  worktreeOf(
    taskId: TaskId,
  ): Promise<{ path: string; baseSha: string | null; repo: string | null }>;
  /** HEAD plus `git status --porcelain` of the task's worktree: what a verifier may not change. */
  worktreeState(taskId: TaskId): Promise<string>;
  /** Undo a verifier's changes to the worktree, back to `before`; true when that worked. */
  restoreWorktree?(taskId: TaskId, before: string): Promise<boolean>;
  /** `leader:<run>` when the task has a live leader above it, else `user` (asks routing, §5.4). */
  routeFor(taskId: TaskId): RouteTo;
  /** `verify.commands` for a repository (§4.10, §15.1), read when a verification starts. */
  commands(repo: string | null): readonly string[];
  bus: Bus;
  log: Logger;
  now(): string;
  model: string;
  /** Verify on its own when an agent hands a task to verification. */
  auto: boolean;
  commandTimeoutMs: number;
  runCommand?: RunCommand;
}

/** Failed verifier checks on one task before its next failure goes to the person, not the leader. */
export const MAX_FAILED_CHECKS = 3;

/**
 * task.verify (§12, §13): the workspace's verify commands first, in the task's worktree; only if
 * they pass does a headless verifier agent judge the acceptance criteria and record a verdict.
 * PASS finishes the task and stops its worker; anything else goes back to the worker and to whoever
 * answers for the task (its leader, else the person) as a verify_fail ask.
 */
export class VerifyService {
  private readonly d: VerifyDeps;
  private readonly runCommand: RunCommand;
  /** Verifications under way, per task: still in the commands stage, or waiting on verifiers. */
  private readonly inFlight = new Map<TaskId, Flight>();
  private offs: (() => void)[] = [];

  constructor(deps: VerifyDeps) {
    this.d = deps;
    this.runCommand = deps.runCommand ?? shellCommand;
  }

  start(): void {
    if (this.offs.length > 0) return;
    this.offs.push(
      this.d.bus.on('core.events', (events) => {
        for (const e of events) this.onEvent(e);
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

  async verify(
    taskRef: string,
    model?: string,
    verifiers?: readonly string[],
  ): Promise<ResultOf<'task.verify'>> {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskRef });
    const models = verifierModels(model, verifiers, this.d.model);
    if (this.inFlight.has(task.id)) {
      throw new CaptainError('conflict', `task ${task.id} is already being verified`);
    }
    this.inFlight.set(task.id, 'commands');
    try {
      this.supersedeFailAsks(task.id);
      const worker = this.workerOf(task.id);
      const wt = await this.d.worktreeOf(task.id);
      const commands = this.d.commands(wt.repo);
      const results: CommandResult[] = [];
      for (const command of commands) {
        const r = await this.runCommand(command, wt.path, this.d.commandTimeoutMs);
        results.push(r);
        if (!r.ok) break;
      }
      if (commands.length > 0) {
        const failed = results.find((r) => !r.ok);
        const verdict = this.record({
          taskId: task.id,
          runId: worker?.id ?? null,
          verifierRunId: null,
          stage: 'commands',
          result: failed === undefined ? 'pass' : 'fail',
          summary:
            failed === undefined
              ? `verify commands passed: ${commands.join(', ')}`
              : `\`${failed.command}\` failed:\n${failed.output}`,
        });
        if (failed !== undefined) {
          this.inFlight.delete(task.id);
          await this.failed(task, verdict, worker);
          return { verdict, verifierRunId: null, verifierRunIds: [] };
        }
      }
      const flight = await this.startPanel(
        task.id,
        models,
        this.brief(task, wt.baseSha, commands),
        false,
      );
      return { verdict: null, verifierRunId: flight.runs[0] ?? null, verifierRunIds: flight.runs };
    } catch (err) {
      this.inFlight.delete(task.id);
      throw err;
    }
  }

  /**
   * A new verification answers the last one's verify_fail ask: it would otherwise stay in Needs you
   * next to the new result (`t` in the TUI re-verifies straight from that ask).
   */
  private supersedeFailAsks(taskId: TaskId): void {
    const core = this.d.core();
    const { items } = core.query.asks.list({ taskId, state: 'open', limit: 200 });
    for (const ask of items) {
      if (ask.kind !== 'verify_fail') continue;
      const out = core.cmd.asks.dismiss(
        { actor: 'system', now: this.d.now() },
        { id: ask.id, reason: 'verified again' },
      );
      this.d.bus.emit('core.events', out.events);
    }
  }

  private async startPanel(
    taskId: TaskId,
    models: string[],
    brief: string,
    retried: boolean,
  ): Promise<Panel> {
    const flight: Panel = {
      runs: [],
      verdicts: new Map(),
      silent: new Set(),
      models,
      brief,
      before: await this.d.worktreeState(taskId),
      retried,
      starting: true,
    };
    for (const m of models) {
      try {
        const run = await this.d.startRun(
          { taskId, role: 'verifier', brief, model: m, policy: VERIFIER_POLICY },
          'system',
        );
        flight.runs.push(run.id);
        this.inFlight.set(taskId, flight);
      } catch (err) {
        // Verifiers already started still count; the panel is just smaller.
        if (flight.runs.length === 0) throw err;
        this.d.log.warn('a cross-verifier failed to start', { task: taskId, model: m });
      }
    }
    flight.starting = false;
    // Verifiers that answered while the rest were starting are judged now.
    if (flight.verdicts.size + flight.silent.size >= flight.runs.length) {
      const last = flight.runs[flight.runs.length - 1];
      if (last !== undefined) this.settle(taskId, flight, last);
    }
    return flight;
  }

  /** verdict.record by the verifier itself (perm: own run). */
  recordFromVerifier(
    runId: RunId,
    p: {
      result: Verdict['result'];
      passed?: number | undefined;
      total?: number | undefined;
      summary: string;
    },
  ): Verdict {
    const run = this.d.core().query.runs.get({ id: runId }).run;
    if (run.role !== 'verifier' || run.taskId === null) {
      throw new CaptainError('forbidden', 'verdict.record is for verifier runs');
    }
    const flight = this.inFlight.get(run.taskId);
    if (
      flight === undefined ||
      flight === 'commands' ||
      !flight.runs.includes(run.id) ||
      flight.verdicts.has(run.id) ||
      flight.silent.has(run.id)
    ) {
      throw new CaptainError(
        'conflict',
        'this verification already has a verdict',
        'record one verdict per verification',
      );
    }
    return this.record({
      taskId: run.taskId,
      runId: this.workerOf(run.taskId)?.id ?? null,
      verifierRunId: run.id,
      stage: 'verifier',
      result: p.result,
      passed: p.passed,
      total: p.total,
      summary: p.summary,
    });
  }

  private record(p: Parameters<Core['cmd']['verdicts']['record']>[1]): Verdict {
    const out = this.d.core().cmd.verdicts.record({ actor: 'system', now: this.d.now() }, p);
    this.d.bus.emit('core.events', out.events);
    return out.result.verdict;
  }

  private onEvent(e: Event): void {
    if (e.type === 'task.verdict_recorded') {
      const parsed = VerdictSchema.safeParse(e.payload['verdict']);
      if (!parsed.success || parsed.data.verifierRunId === null) return;
      const verdict = parsed.data;
      const runId = parsed.data.verifierRunId;
      const flight = this.inFlight.get(verdict.taskId);
      if (flight === undefined || flight === 'commands' || !flight.runs.includes(runId)) return;
      flight.verdicts.set(runId, verdict);
      this.settle(verdict.taskId, flight, runId);
      return;
    }
    if (e.type === 'ask.answered' && e.actor.startsWith('run:')) {
      this.afterLeaderAnswer(e.entityId);
      return;
    }
    if (e.type === 'ask.answered' && e.actor === 'user') {
      void this.afterPersonAnswer(e.entityId).catch((err: unknown) => {
        this.d.log.warn('could not act on the answer to a failed check', {
          ask: e.entityId,
          ...errorFields(err),
        });
      });
      return;
    }
    // An agent handing its task over starts a verification; a person setting verify does not
    // (they may be about to judge it themselves, or will run `capi task verify`).
    if (!this.d.auto || e.type !== 'task.updated' || !e.actor.startsWith('run:')) return;
    const after = e.payload['after'];
    const intent =
      typeof after === 'object' && after !== null
        ? (after as { intent?: unknown }).intent
        : undefined;
    if (intent !== 'verify') return;
    const id = TaskIdSchema.safeParse(e.entityId);
    if (!id.success || this.inFlight.has(id.data)) return;
    void this.verify(id.data).catch((err: unknown) => {
      this.d.log.error('automatic verification failed to start', {
        task: id.data,
        ...errorFields(err),
      });
    });
  }

  /**
   * A leader that answers a failed check ("this is out of scope", "I'll re-verify once the sibling
   * merges") and then waits left the tree still for minutes on the Mac mini (12/17): nothing else
   * verifies a task nobody is working on. So its answer re-verifies it; MAX_FAILED_CHECKS bounds
   * the rounds before the person decides.
   */
  private afterLeaderAnswer(askId: string): void {
    const ask = this.d.core().query.asks.get(askId).ask;
    if (ask.kind !== 'verify_fail' || ask.taskId === null || ask.routeTo === 'user') return;
    this.recheckIfIdle(ask.taskId, 'a leader answer');
  }

  /**
   * The person answered a failed check routed to them (12/17: the answer reached nobody and nothing
   * checked again). A live worker hears it from the asks domain as the person's words. The tree's
   * leader is told here and the task is checked again once that leader's turn ends with nobody
   * working on it; without a leader, at once.
   */
  private async afterPersonAnswer(askId: string): Promise<void> {
    const core = this.d.core();
    const ask = core.query.asks.get(askId).ask;
    if (ask.kind !== 'verify_fail' || ask.taskId === null) return;
    const { task } = core.query.tasks.get({ id: ask.taskId });
    const route = this.d.routeFor(task.id);
    const parsed = RunIdSchema.safeParse(route.slice('leader:'.length));
    const leader = route.startsWith('leader:') && parsed.success ? parsed.data : null;
    if (leader === null) {
      this.recheckIfIdle(task.id, "the person's answer");
      return;
    }
    this.afterTurnOf.set(leader, [...(this.afterTurnOf.get(leader) ?? []), task.id]);
    await this.d.sendToRun(
      leader,
      `[captain] The person answered the failed check of "${task.title}" (${shortId(task.id)}):\n${ask.answer ?? ''}\n\nAct on it now (add a subtask, or tell its worker what to change). When your turn ends with nobody working on the task, Captain checks it again.`,
    );
  }

  /** Leaders told of a person's answer: the tasks to check again when their turn ends. */
  private readonly afterTurnOf = new Map<RunId, TaskId[]>();

  /** Check a task again when nobody works on it: no live worker, no open subtask. */
  private recheckIfIdle(taskId: TaskId, why: string): void {
    if (!this.d.auto) return;
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskId });
    if (task.intent !== 'todo' || this.inFlight.has(task.id)) return;
    const worker = this.workerOf(task.id);
    // A live worker hears the answer and hands the task over again itself.
    if (worker !== null && isLive(worker.state)) return;
    const openKids = [...core.query.tasks.nodes().values()].some(
      (n) =>
        n.parentId === task.id &&
        n.archivedAt === null &&
        n.intent !== 'done' &&
        n.intent !== 'cancelled',
    );
    if (openKids) return;
    void this.verify(task.id).catch((err: unknown) => {
      this.d.log.error('re-verification failed to start', {
        task: task.id,
        after: why,
        ...errorFields(err),
      });
    });
  }

  private onRunChanged(run: Run): void {
    const waiting = this.afterTurnOf.get(run.id);
    if (waiting !== undefined && (run.state === 'idle' || isTerminal(run.state))) {
      this.afterTurnOf.delete(run.id);
      for (const taskId of waiting) this.recheckIfIdle(taskId, "the person's answer");
      return;
    }
    if (run.role !== 'verifier' || run.taskId === null) return;
    const flight = this.inFlight.get(run.taskId);
    if (flight === undefined || flight === 'commands' || !flight.runs.includes(run.id)) return;
    if (flight.verdicts.has(run.id) || flight.silent.has(run.id)) return;
    // A headless verifier goes idle after its one turn. Without a verdict by then it never will.
    if (run.state !== 'idle' && !isTerminal(run.state)) return;
    flight.silent.add(run.id);
    this.settle(run.taskId, flight, run.id);
  }

  /** One verifier has answered (or gone quiet): stop it, and act once the whole panel has. */
  private settle(taskId: TaskId, flight: Panel, runId: RunId): void {
    void (async () => {
      await this.stopQuietly(runId);
      if (flight.starting) return;
      if (flight.verdicts.size + flight.silent.size < flight.runs.length) return;
      if (this.inFlight.get(taskId) !== flight) return;
      this.inFlight.delete(taskId);
      if ((await this.d.worktreeState(taskId)) !== flight.before) {
        // Undo it and check once more; a second offence, or a change that can't be undone safely,
        // goes to the person (#175).
        const restored =
          !flight.retried &&
          ((await this.d.restoreWorktree?.(taskId, flight.before).catch(() => false)) ?? false);
        if (!restored) {
          this.void(taskId);
          return;
        }
        this.d.log.warn('a verifier changed the worktree; undone, checking again', {
          task: taskId,
        });
        await this.startPanel(taskId, flight.models, flight.brief, true);
        return;
      }
      if (flight.silent.size > 0 && !flight.retried) {
        // Haiku sometimes ends its turn without the one command that matters; once more, fresh.
        this.d.log.warn('verifier ended without a verdict; starting it again', { task: taskId });
        await this.startPanel(taskId, flight.models, flight.brief, true);
        return;
      }
      await this.judged(taskId, flight);
    })().catch((err: unknown) => {
      this.d.log.error('acting on a verdict failed', { task: taskId, ...errorFields(err) });
    });
  }

  /** A verifier changed the worktree it was judging: its verdict counts for nothing. */
  private void(taskId: TaskId): void {
    const out = this.d.core().cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      {
        kind: 'stuck',
        taskId,
        routeTo: 'user',
        body: `A verifier changed the worktree of ${shortId(taskId)} (its HEAD or files differ from when it started), so its verdict is void. Look at \`git status\` there, undo what it did, and verify again (\`capi task verify ${shortId(taskId)}\`).`,
      },
    );
    this.d.bus.emit('core.events', out.events);
  }

  private async judged(taskId: TaskId, flight: Panel): Promise<void> {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskId });
    const worker = this.workerOf(task.id);
    const verdicts = flight.runs.flatMap((r) => {
      const v = flight.verdicts.get(r);
      return v === undefined ? [] : [v];
    });
    if (flight.silent.size > 0) {
      const quiet = [...flight.silent].map((r) => shortId(r)).join(', ');
      const out = core.cmd.asks.create(
        { actor: 'system', now: this.d.now() },
        {
          kind: 'stuck',
          taskId,
          routeTo: 'user',
          body: `The verifier ${quiet} stopped without a verdict. Look at its output (\`capi run log ${shortId([...flight.silent][0] ?? '')}\`) and verify again (\`capi task verify ${shortId(taskId)}\`).${verdicts.length > 0 ? `\nThe others said:\n${this.panelLines(verdicts)}` : ''}`,
        },
      );
      this.d.bus.emit('core.events', out.events);
      return;
    }
    const results = new Set(verdicts.map((v) => v.result));
    if (results.size > 1) {
      // Cross-verify disagreed: say who judged what and leave the call to whoever answers for it.
      const out = core.cmd.asks.create(
        { actor: 'system', now: this.d.now() },
        {
          kind: 'verify_fail',
          taskId,
          ...(worker === null ? {} : { runId: worker.id }),
          routeTo: this.d.routeFor(taskId),
          body: `Verifiers disagree on "${task.title}":\n${this.panelLines(verdicts)}\nDecide: \`capi task set ${shortId(taskId)} --intent done\`, or send it back to the worker.`,
        },
      );
      this.d.bus.emit('core.events', out.events);
      return;
    }
    const [first] = verdicts;
    if (first === undefined) return;
    if (first.result !== 'pass') {
      // Agreeing on a non-pass: report the lowest score, and every verifier's reasons.
      const lowest = verdicts.reduce((a, b) => ((b.passed ?? 0) < (a.passed ?? 0) ? b : a));
      const combined =
        verdicts.length === 1 ? lowest : { ...lowest, summary: this.panelLines(verdicts) };
      await this.failed(task, combined, worker);
      return;
    }
    // A person re-verifying a task that an earlier fail sent back to todo (TUI `t`) means it to
    // finish on a pass too (Mac mini 12/17), unless subtasks under it are still open.
    const openKids = [...core.query.tasks.nodes().values()].some(
      (n) =>
        n.parentId === task.id &&
        n.archivedAt === null &&
        n.intent !== 'done' &&
        n.intent !== 'cancelled',
    );
    if (task.intent === 'verify' || (task.intent === 'todo' && !openKids)) {
      const out = core.cmd.tasks.update(
        { actor: 'system', now: this.d.now() },
        { id: task.id, expectVersion: task.version, patch: { intent: 'done' } },
      );
      // Its worker is stopped by FinishedTasks, as for a task finished any other way.
      this.d.bus.emit('core.events', out.events);
    }
  }

  /** One line per verifier: its model, result, score and summary. */
  private panelLines(verdicts: readonly Verdict[]): string {
    return verdicts
      .map((v) => {
        const model =
          v.verifierRunId === null
            ? '?'
            : this.d.core().query.runs.get({ id: v.verifierRunId }).run.model;
        const score = v.passed === null || v.total === null ? '' : ` ${v.passed}/${v.total}`;
        return `- ${model}: ${v.result}${score}: ${v.summary}`;
      })
      .join('\n');
  }

  private async failed(task: Task, verdict: Verdict, worker: Run | null): Promise<void> {
    const core = this.d.core();
    const score =
      verdict.passed === null || verdict.total === null
        ? ''
        : ` (${verdict.passed}/${verdict.total})`;
    const head = `Verification of "${task.title}" ${verdict.result}${score}`;
    // A tree whose fixes don't converge (each check finds something new, the leader adds a draft,
    // round after round: Mac mini 12/17) goes to the person after a few rounds.
    const rounds = core.query.verdicts
      .list(task.id)
      .filter((v) => v.stage === 'verifier' && v.result !== 'pass').length;
    const tooMany = rounds >= MAX_FAILED_CHECKS;
    const out = core.cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      {
        kind: 'verify_fail',
        taskId: task.id,
        ...(worker === null ? {} : { runId: worker.id }),
        routeTo: tooMany ? 'user' : this.d.routeFor(task.id),
        body: tooMany
          ? `${head} (failed check ${String(rounds)}; fixes are not converging, so this comes to you):\n${verdict.summary}`
          : `${head}:\n${verdict.summary}`,
      },
    );
    this.d.bus.emit('core.events', out.events);
    // Back to work: the worker fixes it and hands it over again, which verifies again. A done task
    // that a person checks again (TUI `t`) and that no longer holds reopens too: left done, the
    // failed check reached nobody who would act on it (Mac mini 12/17).
    const now = core.query.tasks.get({ id: task.id }).task;
    if (now.intent === 'verify' || now.intent === 'done') {
      const upd = core.cmd.tasks.update(
        { actor: 'system', now: this.d.now() },
        { id: now.id, expectVersion: now.version, patch: { intent: 'todo' } },
      );
      this.d.bus.emit('core.events', upd.events);
    }
    if (worker !== null && isLive(worker.state)) {
      await this.d
        .sendToRun(
          worker.id,
          `[captain] ${head}:\n${verdict.summary}\n\nFix this, then set the task to verify again.`,
        )
        .catch((err: unknown) => {
          this.d.log.warn('could not tell the worker', { run: worker.id, ...errorFields(err) });
        });
    }
  }

  private async stopQuietly(runId: RunId): Promise<void> {
    try {
      const run = this.d.core().query.runs.get({ id: runId }).run;
      if (isLive(run.state)) await this.d.stopRun(runId);
    } catch (err) {
      this.d.log.warn('could not stop a run after verification', {
        run: runId,
        ...errorFields(err),
      });
    }
  }

  /** The task's newest worker run. */
  private workerOf(taskId: TaskId): Run | null {
    const { items } = this.d.core().query.runs.list({ taskId, limit: 50 });
    return items.find((r) => r.role === 'worker') ?? null;
  }

  private brief(task: Task, baseSha: string | null, commands: readonly string[]): string {
    const core = this.d.core();
    const evidence = core.query.tasks
      .history({ id: task.id, limit: 200 })
      .items.filter((i) => i.type === 'task.logged' && i.text.startsWith('evidence:'))
      .map((i) => `- ${i.text.slice('evidence:'.length).trim()}`);
    return [
      `# Verify: ${task.title}`,
      baseSha === null
        ? 'Another agent did this task in this directory: a plain folder (no git) that the task tree shares, so earlier tasks’ files may be here too. Judge whether the work meets every acceptance criterion. Do not change any file.'
        : 'Another agent did this task in this directory (its git worktree). Judge whether the work meets every acceptance criterion. Do not change any file.',
      `## The task as the worker got it\n\n${core.query.tasks.brief({ id: task.id }).brief}`,
      [
        '## How to check',
        baseSha === null
          ? '- What it produced: the files the evidence names; `ls -la` and read them.'
          : `- What changed: \`git status\`, \`git log --oneline ${baseSha}..HEAD\`, \`git diff ${baseSha}\` (includes uncommitted work).`,
        baseSha === null
          ? '- There is no repository, so no build or test commands.'
          : commands.length === 0
            ? '- No verify commands are configured for this repository.'
            : `- These already passed here: ${commands.map((c) => `\`${c}\``).join(', ')}.`,
        evidence.length === 0
          ? '- The worker logged no evidence.'
          : `- The worker's evidence:\n${evidence.join('\n')}`,
      ].join('\n'),
      [
        '## Report',
        // Mac mini 12/17: a verifier judged a sentence of the brief ("exactly once") as a criterion and
        // returned partial four times. Only the acceptance criteria count.
        'Count the acceptance criteria: only the items the task lists as its acceptance criteria. The rest of the brief is context, not something to judge. For each, decide from what you read whether it holds. Then run exactly once:',
        '`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary "<one line per criterion that does not hold, with why; or: all N criteria hold>"`',
        'pass = every criterion holds; partial = some do; fail = none do, or the work is missing.',
        // Mac mini 12/17: each round a verifier found a new formatting nit, the leader added a draft
        // to fix it, and the root never passed.
        'Judge only what the criteria say. Style, formatting or wording a criterion does not ask for never lowers the result; mention it at the end of the summary as a note if it matters.',
        'You may run the code to check it (it runs in a sandbox); do not change, create or commit any file in this directory: Captain compares it before and after, and a verifier that changed it has its verdict thrown away. A few dangerous commands (force pushes, merges, sudo…) are refused. If a command is refused or fails, judge from what you can read, and say so in the summary. Always record a verdict before you stop, even an uncertain one.',
      ].join('\n\n'),
    ].join('\n\n');
  }
}
