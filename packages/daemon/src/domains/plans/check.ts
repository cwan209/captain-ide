import type { Core } from '@captain/core';
import type { RunPolicy } from '@captain/adapters';
import {
  CaptainError,
  isLive,
  isTerminal,
  RunIdSchema,
  shortId,
  type Actor,
  type PlanFindingField,
  type PlanFindingKind,
  type Run,
  type RunId,
  type TaskDep,
  type TaskId,
  type TaskNode,
} from '@captain/protocol';
import type { Bus } from '../../bus.ts';
import { errorFields, type Logger } from '../../log.ts';
import { GIT_WRITES, type StartRunRequest } from '../runs/index.ts';

/**
 * A plan checker reads the split and the code it is about; it writes nothing but its findings
 * (#109: "never edits the tree"). Like a leader, its directory and git are read-only, so its
 * Bash can explore (ls, git log, grep) but not change anything; nothing it runs waits for a person.
 * It is started with the verifier role (the same read-only reviewer, judging a plan, not a diff)
 * and purpose `plan_check`, so nothing shows it as an acceptance check.
 */
export const CHECKER_POLICY: RunPolicy = {
  allowedTools: ['Bash', 'Read', 'Grep', 'Glob'],
  denyRules: GIT_WRITES,
  permissionMode: 'dontAsk',
  readOnlyCwd: true,
  noUserMcp: true,
};

/** A finding as the daemon stores it: one comment thread on a node, labelled with its kind. */
export interface StoredFinding {
  taskId: TaskId;
  kind: PlanFindingKind;
  field: PlanFindingField;
  quote: string | undefined;
  body: string;
}

/** An open finding left by an earlier check. */
export interface EarlierFinding {
  taskId: TaskId;
  kind: string;
  body: string;
}

export interface PlanCheckDeps {
  core(): Core;
  startRun(req: StartRunRequest, actor: Actor): Promise<Run>;
  stopRun(runId: RunId): Promise<unknown>;
  sendToRun(runId: RunId, text: string): Promise<unknown>;
  /** Captain asked for the check: the result goes to it as a system note. */
  tellCaptain(text: string): Promise<unknown>;
  /** One sentence telling the agent that asked how to read the findings. */
  findingsHint(taskId: TaskId): string;
  /**
   * The task sits in a draft tree Captain made (not the person's own, not a leader's): Captain hears
   * the result and acts on it, whoever ran the check.
   */
  captainDraft(taskId: TaskId): boolean;
  /** Where the checker reads from: its tree's worktree or plain directory (made if missing). */
  placeOf(taskId: TaskId): Promise<{ path: string; plain: boolean }>;
  /** Findings from earlier checks still open under the task: the next checker must not repeat them. */
  openFindings(taskId: TaskId): readonly EarlierFinding[];
  /** Store one finding, authored by the checker run (a #161 comment thread labelled with its kind). */
  addFinding(runId: RunId, f: StoredFinding): void;
  bus: Bus;
  log: Logger;
  now(): string;
  /** Default model: the verifier's. */
  model: string;
  /** Check every plan Captain submits (config planCheckOnSubmit); off in tests unless asked. */
  onSubmit: boolean;
}

interface Check {
  taskId: TaskId;
  runId: RunId;
  /** The checked task and every live node below it: the only nodes findings may point at. */
  nodes: Set<TaskId>;
  findings: number;
  /** Who asked: a Captain or leader run hears the result; a person reads it on the nodes. */
  requester: Actor;
  model: string;
  brief: string;
  retried: boolean;
  /**
   * `plan checked` ran: the result is recorded, but the run keeps its turn until it goes idle. Stopping
   * it at once lost the turn's cost (the result event never came, Mac mini 12/17) and refused the
   * findings it still sent after `checked` in the same command.
   */
  done: boolean;
}

/**
 * plan.check (#109): when Luke splits a task by hand, a headless reviewer reads the split and leaves
 * its findings as comments on the nodes they concern. It never changes the tree: what to do about a
 * finding is the person's call on their own split, Captain's on a draft Captain made (it fixes what it
 * agrees with before the person reviews; whoever ran the check, Captain hears the result).
 *
 * The checker calls `capi plan finding` once per problem and `capi plan checked` at the end. A turn
 * that ends without `checked` is run once more, fresh, as a verifier's is; findings it already left
 * stay.
 */
export class PlanCheckService {
  private readonly d: PlanCheckDeps;
  /** Checks under way, by checker run. */
  private readonly byRun = new Map<RunId, Check>();
  /**
   * Trees already checked on submit. Once per tree: Haiku Captain fixed the findings, resubmitted,
   * got a fresh check with new findings, and looped eight times (~$0.5) on the Mac mini (#194).
   * In memory on purpose: after a daemon restart one more check is cheap, and an explicit
   * `capi plan check` (or K in the TUI) still runs any time.
   */
  private readonly checkedOnSubmit = new Set<TaskId>();
  private offs: (() => void)[] = [];

  constructor(deps: PlanCheckDeps) {
    this.d = deps;
  }

  start(): void {
    if (this.offs.length > 0) return;
    this.offs.push(
      this.d.bus.on('run.changed', (run) => {
        this.onRunChanged(run);
      }),
    );
  }

  stop(): void {
    for (const off of this.offs) off();
    this.offs = [];
  }

  async check(
    ref: string,
    model: string | undefined,
    actor: Actor,
  ): Promise<{ taskId: TaskId; runId: RunId }> {
    const core = this.d.core();
    const { task } = core.query.tasks.get({ id: ref });
    if (task.archivedAt !== null || task.intent === 'cancelled') {
      throw new CaptainError('validation', `task ${shortId(task.id)} is archived or cancelled`);
    }
    const { nodes, deps } = core.query.tasks.tree({ rootId: task.id });
    const live = nodes.filter((n) => n.archivedAt === null && n.intent !== 'cancelled');
    if (live.length < 2) {
      throw new CaptainError(
        'validation',
        `task ${shortId(task.id)} has no subtasks to check`,
        'split it first (capi task new … --parent), then check the split',
      );
    }
    for (const c of this.byRun.values()) {
      if (c.nodes.has(task.id) || live.some((n) => n.id === c.taskId)) {
        throw new CaptainError(
          'conflict',
          `a plan check of ${shortId(c.taskId)} is already running (${shortId(c.runId)})`,
          'wait for it: its findings appear as comments on the nodes',
        );
      }
    }
    const parent = task.parentId === null ? null : core.query.tasks.get({ id: task.parentId }).task;
    const place = await this.d.placeOf(task.id);
    const used = model ?? this.d.model;
    const brief = checkerBrief(
      task.id,
      live,
      deps,
      parent,
      place.plain,
      this.d.openFindings(task.id),
      core.query.plans.get({ id: task.id }).plan?.prose ?? '',
    );
    const run = await this.d.startRun(
      {
        taskId: task.id,
        role: 'verifier',
        purpose: 'plan_check',
        brief,
        model: used,
        cwd: place.path,
        policy: CHECKER_POLICY,
      },
      actor,
    );
    this.byRun.set(run.id, {
      taskId: task.id,
      runId: run.id,
      nodes: new Set(live.map((n) => n.id)),
      findings: 0,
      requester: actor,
      model: used,
      brief,
      retried: false,
      done: false,
    });
    this.note(task.id, `plan check started (${used}, run ${shortId(run.id)})`);
    return { taskId: task.id, runId: run.id };
  }

  /**
   * After Captain submits a plan for review: check it once, so the person sees the findings next to the
   * plan, and Captain hears them and can fix the plan before the person gets to it (Mac mini 12/17:
   * Haiku Captain wrote "first the backend, then the page" and added no dependency). A check already
   * running on that tree is enough, and so is one earlier submit check of it; a failure to start is
   * logged, never the submit's problem.
   */
  async afterSubmit(rootId: TaskId, actor: Actor): Promise<void> {
    if (!this.d.onSubmit || actor !== 'captain') return;
    if (this.checkedOnSubmit.has(rootId)) return;
    if ([...this.byRun.values()].some((c) => c.nodes.has(rootId))) return;
    this.checkedOnSubmit.add(rootId);
    try {
      await this.check(rootId, undefined, actor);
    } catch (err) {
      this.d.log.warn('could not check a submitted plan', { task: rootId, ...errorFields(err) });
    }
  }

  /** plan.finding by the checker itself. */
  finding(
    runId: RunId,
    p: {
      taskId: string;
      kind: PlanFindingKind;
      field: PlanFindingField;
      quote?: string | undefined;
      body: string;
    },
  ): { taskId: TaskId; findings: number } {
    const check = this.checkOf(runId);
    const { task } = this.d.core().query.tasks.get({ id: p.taskId });
    if (!check.nodes.has(task.id)) {
      throw new CaptainError(
        'validation',
        `task ${shortId(task.id)} is not part of the split you are checking`,
        `point at ${shortId(check.taskId)} or a task below it`,
      );
    }
    let quote = p.quote?.trim();
    if (p.field === 'node') {
      quote = undefined;
    } else {
      const text = task[p.field];
      if (quote === undefined || quote === '') {
        throw new CaptainError(
          'validation',
          `--quote is required with --field ${p.field}`,
          'copy the exact words from that field, or use --field node',
        );
      }
      // An anchor that is not in the text would be an orphan from birth (#161); one that is there
      // twice would point at either.
      if (text.split(quote).length > 2) {
        throw new CaptainError(
          'validation',
          `"${quote}" appears more than once in the ${p.field} of ${shortId(task.id)}`,
          'quote a few more words so it is unique, or use --field node',
        );
      }
      if (!text.includes(quote)) {
        throw new CaptainError(
          'validation',
          `the ${p.field} of ${shortId(task.id)} does not contain "${quote}"`,
          'copy a few words exactly as they appear, or use --field node',
        );
      }
    }
    this.d.addFinding(runId, {
      taskId: task.id,
      kind: p.kind,
      field: p.field,
      quote,
      body: p.body,
    });
    check.findings += 1;
    return { taskId: task.id, findings: check.findings };
  }

  /** plan.checked by the checker itself: the check is over. */
  checked(runId: RunId, summary: string): { taskId: TaskId; findings: number } {
    const check = this.checkOf(runId);
    if (check.done) {
      throw new CaptainError('conflict', 'this plan check already has its summary');
    }
    check.done = true;
    this.finish(check, `plan check done: ${count(check.findings)}. ${summary}`);
    return { taskId: check.taskId, findings: check.findings };
  }

  private checkOf(runId: RunId): Check {
    const check = this.byRun.get(runId);
    if (check === undefined) {
      throw new CaptainError(
        'forbidden',
        'plan.finding and plan.checked are for a running plan check',
        'only the checker that `capi plan check` started records findings',
      );
    }
    return check;
  }

  private onRunChanged(run: Run): void {
    const check = this.byRun.get(run.id);
    if (check === undefined) return;
    // A headless checker goes idle after its one turn; without `checked` by then it never will.
    if (run.state !== 'idle' && !isTerminal(run.state)) return;
    this.byRun.delete(run.id);
    void (async () => {
      await this.stopQuietly(run.id);
      if (check.done) return;
      if (!check.retried) {
        this.d.log.warn('plan checker ended without `plan checked`; starting it again', {
          task: check.taskId,
        });
        const again = await this.d.startRun(
          {
            taskId: check.taskId,
            role: 'verifier',
            purpose: 'plan_check',
            brief: `${check.brief}\n\n${RETRY_NOTE(check.findings, check.taskId)}`,
            model: check.model,
            cwd: run.cwd,
            policy: CHECKER_POLICY,
          },
          'system',
        );
        this.byRun.set(again.id, { ...check, runId: again.id, retried: true });
        return;
      }
      this.finish(
        check,
        `plan check stopped without a summary (run ${shortId(run.id)}): ${count(check.findings)} left on the nodes`,
      );
    })().catch((err: unknown) => {
      this.d.log.error('plan check could not finish', { task: check.taskId, ...errorFields(err) });
    });
  }

  /** Record the outcome on the checked task, stop the checker, tell an agent that asked. */
  private finish(check: Check, text: string): void {
    this.note(check.taskId, text);
    // The dock drops ids from system lines (dock.ts): the title is what a person reads there.
    const title = this.d.core().query.tasks.get({ id: check.taskId }).task.title;
    const head = `Plan check of "${title}" (${check.taskId}): ${text}`;
    const fromRun = check.requester.startsWith('run:');
    const own = !fromRun && this.captainDraft(check.taskId);
    if (check.requester === 'captain' || own) {
      const message = own
        ? `${head}\n${ownDraftSteps(check, check.requester === 'captain' ? '' : 'The person ran this check on your draft. ')}`
        : `${head}\n${this.d.findingsHint(check.taskId)} Nothing in the tree was changed.`;
      void this.d.tellCaptain(message).catch((err: unknown) => {
        this.d.log.warn('could not tell Captain a plan check ended', errorFields(err));
      });
      return;
    }
    const asker = RunIdSchema.safeParse(check.requester.slice('run:'.length));
    if (!fromRun || !asker.success) return;
    const to = asker.data;
    const message = `${head}\n${this.d.findingsHint(check.taskId)} Nothing in the tree was changed.`;
    void this.d.sendToRun(to, `[captain] ${message}`).catch((err: unknown) => {
      this.d.log.warn('could not tell the run that asked for a plan check', {
        run: to,
        ...errorFields(err),
      });
    });
  }

  private captainDraft(taskId: TaskId): boolean {
    try {
      return this.d.captainDraft(taskId);
    } catch (err) {
      this.d.log.warn('could not tell who drafted a checked plan', {
        task: taskId,
        ...errorFields(err),
      });
      return false;
    }
  }

  private note(taskId: TaskId, text: string): void {
    try {
      const out = this.d
        .core()
        .cmd.tasks.log({ actor: 'system', now: this.d.now() }, { id: taskId, kind: 'note', text });
      this.d.bus.emit('core.events', out.events);
    } catch (err) {
      this.d.log.warn('could not log on the checked task', { task: taskId, ...errorFields(err) });
    }
  }

  private async stopQuietly(runId: RunId): Promise<void> {
    try {
      const run = this.d.core().query.runs.get({ id: runId }).run;
      if (isLive(run.state)) await this.d.stopRun(runId);
    } catch (err) {
      this.d.log.warn('could not stop a plan checker', { run: runId, ...errorFields(err) });
    }
  }
}

const count = (n: number) => (n === 1 ? '1 finding' : `${n} findings`);

/**
 * What Captain does with findings on its own draft. Told only to read them, Haiku Captain listed six
 * to the person, asked "shall I?" and changed nothing; the plan was approved with five open and an
 * empty top-level acceptance (M4 acceptance, 12/17). The person reviews after this, so fixing what it
 * agrees with is Captain's job, not a question; what it rejects stays open with its reason.
 */
function ownDraftSteps(check: Check, who: string): string {
  const root = check.taskId;
  if (check.findings === 0) return `${who}No findings: nothing to change, and no need to reply.`;
  return [
    `${who}This is your own draft and the person has not reviewed it yet: act on the findings now, without asking them first.`,
    `1. Read them: \`capi comment list --root-id ${root} --state open\` (author = the checker run, label = kind; reply to the thread id).`,
    '2. Each finding you agree with: fix the tree now (`capi task set <id> --expect-version <v> --acceptance/--brief …`, <v> from `capi task get <id> --json`; `capi task block <first> <then>` for order, `capi task new … --parent <id>` to split), then `capi comment reply <thread> --body "<what you changed>"` and `capi comment resolve <thread>`.',
    '3. Each one you disagree with, or that only the person can decide: `capi comment reply <thread> --body "<your reason, or the question for them>"` and leave it open.',
    '4. Then tell the person in two or three lines what you fixed and what is left for them. The plan stays in their Needs you: do not submit it again for these fixes.',
  ].join('\n');
}

const RETRY_NOTE = (n: number, taskId: TaskId) =>
  `## Again\n\nAn earlier checker ended without running \`capi plan checked\`. ${n === 0 ? 'It left no findings.' : `It already left ${count(n)} (\`capi comment list --root-id ${shortId(taskId)}\` shows them): do not repeat those.`} Finish the review and end with \`capi plan checked\`.`;

/** One node as the checker sees it: id, title, size, model, dependencies, brief, acceptance. */
function nodeBlock(
  n: TaskNode,
  depth: number,
  deps: readonly TaskDep[],
  title: Map<TaskId, string>,
): string {
  const after = deps
    .filter((d) => d.blockedId === n.id)
    .map((d) => `${shortId(d.blockerId)} ${title.get(d.blockerId) ?? ''}`.trim());
  const facts = [
    n.size === null ? 'size: not set' : `size: ${n.size}`,
    ...(n.model === null ? [] : [`model: ${n.model}`]),
    after.length === 0 ? 'depends on: nothing' : `depends on: ${after.join('; ')}`,
  ];
  const indent = '#'.repeat(Math.min(depth + 3, 6));
  return [
    `${indent} ${shortId(n.id)} ${n.title}`,
    facts.join(' · '),
    `Brief:\n${n.brief.trim() === '' ? '(empty)' : n.brief.trim()}`,
    `Acceptance:\n${n.acceptance.trim() === '' ? '(empty)' : n.acceptance.trim()}`,
  ].join('\n\n');
}

/** The checker's whole brief: the split inline, so it needs no tool to read the tree. */
export function checkerBrief(
  rootId: TaskId,
  nodes: readonly TaskNode[],
  deps: readonly TaskDep[],
  parent: { id: TaskId; title: string; brief: string } | null,
  plain: boolean,
  earlier: readonly EarlierFinding[] = [],
  prose = '',
): string {
  const title = new Map(nodes.map((n) => [n.id, n.title]));
  const depth = new Map<TaskId, number>();
  const blocks = nodes.map((n) => {
    const d = n.id === rootId ? 0 : (depth.get(n.parentId ?? rootId) ?? 0) + 1;
    depth.set(n.id, d);
    return nodeBlock(n, d, deps, title);
  });
  const root = nodes.find((n) => n.id === rootId);
  return [
    `# Check the plan: ${root?.title ?? shortId(rootId)}`,
    'This task was split into subtasks, by a person or by Captain. Agents will run each leaf on its own, in dependency order, knowing only its own brief and acceptance (and a short summary of its parent). Review the split before it runs and leave findings where they apply. You do not change the plan; the person decides what to do with your findings.',
    parent === null
      ? ''
      : `## Context: the task above it\n\n${shortId(parent.id)} ${parent.title}\n\n${parent.brief.trim()}`,
    prose.trim() === ''
      ? ''
      : `## The plan's prose\n\nWhat the planner wrote about the approach. It is context for the split, and a promise the split must keep: any order it describes must be a dependency below.\n\n${prose.trim()}`,
    `## The split\n\nThe first section is the task being split; the ones below are its subtasks, nested by heading level.\n\n${blocks.join('\n\n')}`,
    [
      '## What to look for',
      '- missing_work: something the top task needs that no subtask covers (tests, migrations, docs, wiring the pieces together, cleanup).',
      '- dependency: a subtask that needs another one’s output but could start before it; or a dependency that is not needed and only slows the plan.',
      '- granularity: a subtask far bigger than its siblings (should be split), or several tiny ones that are really one task.',
      '- unverifiable: acceptance that is empty, or that nobody could check ("works well", "clean code"): say what to run or look at instead.',
      '- parallel: subtasks chained by dependencies that could run at the same time.',
      '- unclear: a brief another agent could not act on without asking (which file, which API, what output).',
      '- order: the prose or a brief says one part comes before another ("first the API, then the page", "after the schema is in"), but no "depends on" below enforces it, so both would start at the same time. Put it on the task that must wait and name what it should depend on. This is the most common mistake: check every sentence that implies an order.',
      plain
        ? 'This work has no repository; you start in its shared folder, which may be empty. Judge the plan from what it says.'
        : 'You start in the repository the work will happen in. Read code to check the plan against it (what exists, what would also have to change); you cannot change anything here.',
      'Report only real problems, most important first; at most about ten. A sound split may get none.',
    ].join('\n'),
    earlier.length === 0
      ? ''
      : `## Already reported\n\nEarlier checks left these findings, still open (the person has not dealt with them yet). Do not report them again, even in other words; report only what they miss. If one no longer holds because the plan changed, say so in your summary.\n\n${earlier.map((f) => `- ${shortId(f.taskId)} [${f.kind}] ${f.body.replace(/\s+/g, ' ')}`).join('\n')}`,
    [
      '## How to report',
      'For each problem, run once (the task id is the short id in the heading):',
      '`capi plan finding <task id> --kind <missing_work|dependency|granularity|unverifiable|parallel|unclear|order> --body "<what is wrong, and what to change>"`',
      'To point at specific words, add `--field <title|brief|acceptance> --quote "<words copied exactly from that field>"`. Missing work belongs on the task that should hold it, or on the top task.',
      'When you are done, run exactly once, even if you found nothing:',
      '`capi plan checked --summary "<one or two sentences: is this split ready to run?>"`',
    ].join('\n\n'),
  ]
    .filter((s) => s !== '')
    .join('\n\n');
}
