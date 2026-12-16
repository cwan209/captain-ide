import type { Core } from '@captain/core';
import {
  CaptainError,
  isLive,
  isTerminal,
  shortId,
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
 * A verifier reads and judges; it never edits (§10.4, §13). Only read tools exist, Bash runs
 * without asking only for `capi` and read-only git, and dontAsk refuses the rest (as for Captain).
 */
export const VERIFIER_POLICY: RunPolicy = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  allowRules: [
    'Read',
    'Grep',
    'Glob',
    'Bash(capi:*)',
    'Bash(git status:*)',
    'Bash(git log:*)',
    'Bash(git diff:*)',
    'Bash(git show:*)',
    'Bash(ls:*)',
  ],
  permissionMode: 'dontAsk',
  noUserMcp: true,
};

export interface VerifyDeps {
  core(): Core;
  startRun(req: StartRunRequest, actor: Actor): Promise<Run>;
  sendToRun(runId: RunId, text: string): Promise<unknown>;
  stopRun(runId: RunId): Promise<unknown>;
  /** The task's worktree, created if needed (the git domain's ensure). */
  worktreeOf(taskId: TaskId): Promise<{ path: string; baseSha: string }>;
  /** `leader:<run>` when the task has a live leader above it, else `user` (asks routing, §5.4). */
  routeFor(taskId: TaskId): RouteTo;
  /** Workspace `verify.commands` (§4.10, §15), read when a verification starts. */
  commands(): readonly string[];
  bus: Bus;
  log: Logger;
  now(): string;
  model: string;
  /** Verify on its own when an agent hands a task to verification. */
  auto: boolean;
  commandTimeoutMs: number;
  runCommand?: RunCommand;
}

/**
 * task.verify (§12, §13): the workspace's verify commands first, in the task's worktree; only if
 * they pass does a headless verifier agent judge the acceptance criteria and record a verdict.
 * PASS finishes the task and stops its worker; anything else goes back to the worker and to whoever
 * answers for the task (its leader, else the person) as a verify_fail ask.
 */
export class VerifyService {
  private readonly d: VerifyDeps;
  private readonly runCommand: RunCommand;
  /** Verifications under way, per task: the verifier run once one is started. */
  private readonly inFlight = new Map<TaskId, RunId | 'commands'>();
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

  async verify(taskRef: string, model?: string): Promise<ResultOf<'task.verify'>> {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: taskRef });
    if (this.inFlight.has(task.id)) {
      throw new CaptainError('conflict', `task ${task.id} is already being verified`);
    }
    this.inFlight.set(task.id, 'commands');
    try {
      const worker = this.workerOf(task.id);
      const wt = await this.d.worktreeOf(task.id);
      const commands = this.d.commands();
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
          return { verdict, verifierRunId: null };
        }
      }
      const run = await this.d.startRun(
        {
          taskId: task.id,
          role: 'verifier',
          brief: this.brief(task, wt.baseSha, commands),
          model: model ?? this.d.model,
          policy: VERIFIER_POLICY,
        },
        'system',
      );
      this.inFlight.set(task.id, run.id);
      return { verdict: null, verifierRunId: run.id };
    } catch (err) {
      this.inFlight.delete(task.id);
      throw err;
    }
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
    if (this.inFlight.get(run.taskId) !== run.id) {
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
      if (!parsed.success || parsed.data.stage !== 'verifier') return;
      const verdict = parsed.data;
      void this.judged(verdict).catch((err: unknown) => {
        this.d.log.error('acting on a verdict failed', {
          task: verdict.taskId,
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

  private onRunChanged(run: Run): void {
    if (run.role !== 'verifier' || run.taskId === null) return;
    if (this.inFlight.get(run.taskId) !== run.id) return;
    // A headless verifier goes idle after its one turn. Without a verdict by then it never will.
    if (run.state !== 'idle' && !isTerminal(run.state)) return;
    this.inFlight.delete(run.taskId);
    const taskId = run.taskId;
    void (async () => {
      const out = this.d.core().cmd.asks.create(
        { actor: 'system', now: this.d.now() },
        {
          kind: 'stuck',
          taskId,
          routeTo: 'user',
          body: `The verifier ${shortId(run.id)} stopped without a verdict. Look at its output (\`capi run log ${shortId(run.id)}\`) and verify again (\`capi task verify ${shortId(taskId)}\`).`,
        },
      );
      this.d.bus.emit('core.events', out.events);
      if (isLive(run.state)) await this.d.stopRun(run.id);
    })().catch((err: unknown) => {
      this.d.log.error('verifier without verdict', { run: run.id, ...errorFields(err) });
    });
  }

  private async judged(verdict: Verdict): Promise<void> {
    const core = this.d.core();
    this.inFlight.delete(verdict.taskId);
    const { task } = core.query.tasks.get({ id: verdict.taskId });
    const worker = this.workerOf(task.id);
    if (verdict.verifierRunId !== null) await this.stopQuietly(verdict.verifierRunId);
    if (verdict.result !== 'pass') {
      await this.failed(task, verdict, worker);
      return;
    }
    if (task.intent === 'verify') {
      const out = core.cmd.tasks.update(
        { actor: 'system', now: this.d.now() },
        { id: task.id, expectVersion: task.version, patch: { intent: 'done' } },
      );
      this.d.bus.emit('core.events', out.events);
    }
    // A finished worker sits idle for good; its work is judged, so free the process.
    if (worker !== null && isLive(worker.state)) await this.stopQuietly(worker.id);
  }

  private async failed(task: Task, verdict: Verdict, worker: Run | null): Promise<void> {
    const core = this.d.core();
    const score =
      verdict.passed === null || verdict.total === null
        ? ''
        : ` (${verdict.passed}/${verdict.total})`;
    const head = `Verification of "${task.title}" ${verdict.result}${score}`;
    const out = core.cmd.asks.create(
      { actor: 'system', now: this.d.now() },
      {
        kind: 'verify_fail',
        taskId: task.id,
        ...(worker === null ? {} : { runId: worker.id }),
        routeTo: this.d.routeFor(task.id),
        body: `${head}:\n${verdict.summary}`,
      },
    );
    this.d.bus.emit('core.events', out.events);
    // Back to work: the worker fixes it and hands it over again, which verifies again.
    const now = core.query.tasks.get({ id: task.id }).task;
    if (now.intent === 'verify') {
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

  private brief(task: Task, baseSha: string, commands: readonly string[]): string {
    const core = this.d.core();
    const evidence = core.query.tasks
      .history({ id: task.id, limit: 200 })
      .items.filter((i) => i.type === 'task.logged' && i.text.startsWith('evidence:'))
      .map((i) => `- ${i.text.slice('evidence:'.length).trim()}`);
    return [
      `# Verify: ${task.title}`,
      'Another agent did this task in this directory (its git worktree). Judge whether the work meets every acceptance criterion. Do not change any file.',
      `## The task as the worker got it\n\n${core.query.tasks.brief({ id: task.id }).brief}`,
      [
        '## How to check',
        `- What changed: \`git status\`, \`git log --oneline ${baseSha}..HEAD\`, \`git diff ${baseSha}\` (includes uncommitted work).`,
        commands.length === 0
          ? '- No verify commands are configured for this workspace.'
          : `- These already passed here: ${commands.map((c) => `\`${c}\``).join(', ')}.`,
        evidence.length === 0
          ? '- The worker logged no evidence.'
          : `- The worker's evidence:\n${evidence.join('\n')}`,
      ].join('\n'),
      [
        '## Report',
        'Count the acceptance criteria. For each, decide from what you read whether it holds. Then run exactly once:',
        '`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary "<one line per criterion that does not hold, with why; or: all N criteria hold>"`',
        'pass = every criterion holds; partial = some do; fail = none do, or the work is missing.',
      ].join('\n\n'),
    ].join('\n\n');
  }
}
