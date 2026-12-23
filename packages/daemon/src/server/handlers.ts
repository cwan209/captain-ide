import type { CommandOutput, Core, Ctx } from '@captain/core';
import {
  CaptainError,
  RunIdSchema,
  RunStateSchema,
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

/** Run states that still hold, or will hold, a process. */
const UNFINISHED = RunStateSchema.options.filter((s) => !isTerminal(s));
import { parseDuration, type Clock } from '../clock.ts';
import { branchTarget, Worktrees } from '../domains/git/index.ts';
import type { PlanReviews } from '../domains/plans/reviews.ts';
import type { PlanCheckService } from '../domains/plans/check.ts';
import { AsksService } from '../domains/asks/service.ts';
import { CodeService } from '../domains/code/index.ts';
import type { CaptainService } from '../domains/captain/index.ts';
import type { ConnectorsService } from '../domains/connectors/service.ts';
import { keyframeDirOf, listKeyframes, readKeyframe } from '../domains/runs/keyframes.ts';
import { readLogChunk } from '../domains/runs/logRead.ts';
import type { SourcesService } from '../domains/sources/index.ts';
import type { SubscriptionsService } from '../domains/subscriptions/index.ts';
import type { VerifyService } from '../domains/verify/index.ts';
import type { DbBackups } from '../lifecycle/backup.ts';
import type { Logger } from '../log.ts';
import type { RunsService } from '../domains/runs/index.ts';
import type { Caller } from './identity.ts';
import type { WebAuth } from './web/auth.ts';
import type { WebConfirm } from './web/confirm.ts';
import type { AgentLimits } from './limits.ts';

export interface HandlerCtx {
  caller: Caller;
  opts: CallOptions;
  /** Aborts when the caller's connection closes (a hook that was killed). */
  signal?: AbortSignal;
}

export type Handler<M extends MethodName> = (
  params: ParsedParamsOf<M>,
  ctx: HandlerCtx,
) => Promise<ResultOf<M>> | ResultOf<M>;

export type Handlers = { [M in MethodName]?: Handler<M> };

/**
 * Methods with no handler. The handler-table test keeps this list exact, so a method can't
 * silently stay unimplemented or be implemented twice. Trials (protocol 1.19) and the task report (1.20) are Rust only: this
 * daemon is frozen (CLAUDE.md).
 */
export const PENDING: readonly MethodName[] = [
  'trial.start',
  'trial.show',
  'trial.list',
  'trial.stop',
  'trial.pick',
  'trial.diff',
  'trial.presets',
  'trial.stats',
  'task.report',
  // The shared browser (§20) is built only in the Rust daemon (docs/proposals/V2-RUST.md): the TS
  // daemon is frozen and answers these as not implemented.
  'browser.open',
  'browser.list',
  'browser.snapshot',
  'browser.screenshot',
  'browser.click',
  'browser.type',
  'browser.goto',
  'browser.back',
  'browser.reload',
  'browser.close',
  'browser.console',
  'browser.evidence',
  'browser.allow',
  'browser.takeover',
  'browser.release',
  'browser.stop',
  'browser.frame',
  'browser.input',
  'wiki.list',
  'wiki.show',
  'wiki.search',
  'wiki.create',
  'wiki.edit',
  'wiki.supersede',
  'wiki.link',
  'wiki.unlink',
  'artifact.add',
  'artifact.list',
  'artifact.set',
  'repo.create',
  // External tokens (1.25) are Rust only.
  'token.create',
  'token.list',
  'token.revoke',
  // Open-in-editor (1.30) is Rust only.
  'code.dir',
  // Taking back a message (1.37) is Rust only.
  'captain.recall',
  // A worker's own PR (1.40) is Rust only.
  'task.openPr',
  // A task's PRs at a glance (1.49) are Rust only.
  'task.prs',
  // Comments on a diff (1.42) are Rust only.
  'comment.review',
  // Plans in parts (1.44) are Rust only.
  'plan.setParts',
  // An agent's closing words (1.48) are Rust only.
  'task.result',
];

export interface HandlerDeps {
  core(): Core;
  runs(): RunsService;
  worktrees(): Worktrees;
  sources(): SourcesService;
  subscriptions(): SubscriptionsService;
  verify(): VerifyService;
  /** Needs-you reviews of draft plans (plan.submit). */
  planReviews(): PlanReviews;
  /** plan.check: a read-only reviewer of a split (#109). */
  planCheck(): PlanCheckService;
  /** The daily DB backup (§5.7). */
  backups(): DbBackups;
  /** Work through cleanup jobs (§5.9 step 3): all pending ones, or one. */
  cleanup(jobId?: string): Promise<void>;
  captain(): CaptainService;
  connectors(): ConnectorsService;
  clock: Clock;
  /** CAPTAIN_TEST=1: test-only methods (system.clockAdvance) answer. */
  testMode: boolean;
  limits: AgentLimits;
  bus: Bus;
  log: Logger;
  defaultModel: string;
  status(): Omit<DaemonStatus, 'protocol'>;
  /**
   * The browser shell (§9.4): its sign-in, its confirm page, and the ports they listen on
   * (null: off or not bound).
   */
  web: { auth: WebAuth; confirm: WebConfirm; port(): number | null; confirmPort(): number | null };
}

/** Method name → domain service or core call (§4.6). Parsing, auth and result checks live in dispatch. */
export function createHandlers(d: HandlerDeps): Handlers {
  const ctx = ({ caller, opts }: HandlerCtx): Ctx => ({
    actor: caller.actor,
    now: d.clock.now(),
    ...(opts.dryRun === undefined ? {} : { dryRun: opts.dryRun }),
    ...(opts.idempotencyKey === undefined ? {} : { idempotencyKey: opts.idempotencyKey }),
  });
  /** Stateless: built per call so it always sees the live core and worktrees. */
  const code = (): CodeService => {
    const worktrees = d.worktrees();
    return new CodeService({
      core: d.core(),
      worktrees,
      ...(worktrees.gitEnv === undefined ? {} : { gitEnv: worktrees.gitEnv }),
    });
  };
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
    'connector.list': () => ({ items: d.connectors().list() }),
    'connector.add': (p) => ({ connector: d.connectors().add(p) }),
    'connector.login': (p) => d.connectors().login(p.name),
    'connector.complete': async (p) => ({ connector: await d.connectors().complete(p.url) }),
    'connector.set': (p) => ({
      connector: d.connectors().set(p.name, {
        ...(p.roles === undefined ? {} : { roles: p.roles }),
        ...(p.autoApprove === undefined ? {} : { autoApprove: p.autoApprove }),
      }),
    }),
    'connector.remove': (p) => ({ removed: d.connectors().remove(p.name) }),
    'db.backup': () => d.backups().run(),
    'db.backups': () => d.backups().overview(),
    'web.login': () => {
      const port = d.web.port();
      if (port === null) {
        throw new CaptainError(
          'daemon_unavailable',
          'the browser version is not running',
          'its port may be taken or CAPTAIN_WEB_PORT=off; see the daemon log',
        );
      }
      const { code, expiresAtMs } = d.web.auth.mintCode();
      return {
        url: `http://127.0.0.1:${String(port)}/auth?code=${code}`,
        expiresAt: new Date(expiresAtMs).toISOString(),
      };
    },
    'web.sessions': () => ({ items: d.web.auth.list() }),
    'web.logout': () => ({ revoked: d.web.auth.revokeAll() }),
    'web.confirmStart': (p) => {
      const port = d.web.confirmPort();
      if (port === null) {
        throw new CaptainError(
          'daemon_unavailable',
          'the confirm page is not running',
          'use `capi … --yes`; see the daemon log',
        );
      }
      const { host, ...ask } = p;
      const { id, expiresAtMs } = d.web.confirm.start(ask);
      return {
        id,
        url: `http://${host}:${String(port)}/confirm/${id}`,
        expiresAt: new Date(expiresAtMs).toISOString(),
      };
    },
    'web.confirmStatus': (p) => ({ state: d.web.confirm.status(p.id) }),
    'system.whoami': (_p, { caller }) => ({
      actor: caller.actor,
      kind: caller.kind,
      runId: caller.run?.id ?? null,
      taskId: caller.run?.taskId ?? null,
      scopeRootId: null,
      allowedMethods: METHOD_NAMES.filter((m) => METHODS[m].perm[caller.kind] !== undefined),
      limits: d.limits.values,
    }),

    'system.clockAdvance': (p) => {
      if (!d.testMode)
        throw new CaptainError('forbidden', 'system.clockAdvance is for test builds');
      d.clock.advance(parseDuration(p.by));
      return { now: d.clock.now() };
    },

    'system.repos': () => d.worktrees().repos(),
    'system.orphans': async () => ({
      runDirs: await d.runs().orphanRunDirs(),
      worktrees: await d.worktrees().orphans(),
    }),
    'system.removeOrphans': async (p) => {
      const removed: string[] = [];
      const skipped: string[] = [];
      for (const path of p.paths) {
        const ok =
          (await d.runs().removeOrphanRunDir(path)) || (await d.worktrees().removeOrphan(path));
        (ok ? removed : skipped).push(path);
      }
      return { removed, skipped };
    },

    'task.create': async (p, h) => {
      // A repository that is not there fails now, not when the first worker starts.
      if (p.repo !== undefined && p.parentId === undefined) await d.worktrees().resolveRepo(p.repo);
      // What Captain plans is a plan until the person approves it (Luke 12/16: a tree Captain made
      // started running at once). That holds under an approved task too: subtasks Captain added to
      // a task the person made in the TUI were dispatched 3 s later (12/17). Captain asks for
      // `approved` itself when it judges the work simple enough for one task. Leaders' and the
      // person's tasks join their parent's phase.
      const planned =
        h.caller.kind === 'captain' && p.phase === undefined
          ? { ...p, phase: 'draft' as const }
          : p;
      if (h.opts.dryRun !== true) {
        const parentPhase =
          p.parentId === undefined
            ? undefined
            : d.core().query.tasks.get({ id: p.parentId }).task.phase;
        const draft = p.option === true || (planned.phase ?? parentPhase) === 'draft';
        d.limits.createTask(h.caller, p.parentId, d.core(), draft);
      }
      // Runnable work must know where it runs (§15.2); a draft may settle it before approval.
      if (planned.parentId === undefined) {
        if ((planned.phase ?? 'approved') === 'approved' && planned.repo === undefined) {
          await d.worktrees().requireRepo({
            title: planned.title,
            repo: null,
            noRepo: planned.noRepo === true,
          });
        }
      } else {
        const parent = d.core().query.tasks.get({ id: planned.parentId }).task;
        if ((planned.phase ?? parent.phase) === 'approved') {
          await d.worktrees().requireRepo({ taskId: parent.id });
        }
      }
      return run(d.core().cmd.tasks.create(ctx(h), planned), h);
    },
    'task.get': (p) => d.core().query.tasks.get(p),
    'task.tree': (p) => d.core().query.tasks.tree(p),
    'task.update': async (p, h) => {
      if (typeof p.patch.repo === 'string') await d.worktrees().resolveRepo(p.patch.repo);
      // Taking an approved tree's place away (back to the workspace) must still leave it one.
      if (p.patch.repo === null || p.patch.noRepo === false) {
        const { task } = d.core().query.tasks.get({ id: p.id });
        if (task.parentId === null && task.phase === 'approved') {
          await d.worktrees().requireRepo({
            title: task.title,
            repo: p.patch.repo === null ? null : task.repo,
            noRepo: p.patch.noRepo ?? (p.patch.repo === null ? false : task.noRepo),
          });
        }
      }
      return run(d.core().cmd.tasks.update(ctx(h), p), h);
    },
    'task.move': (p, h) => run(d.core().cmd.tasks.move(ctx(h), p), h),
    'task.addDep': (p, h) => run(d.core().cmd.tasks.addDep(ctx(h), p), h),
    'task.removeDep': (p, h) => run(d.core().cmd.tasks.removeDep(ctx(h), p), h),
    'task.log': (p, h) => run(d.core().cmd.tasks.log(ctx(h), p), h),
    'task.history': (p) => d.core().query.tasks.history(p),
    'task.commits': (p) => {
      const core = d.core();
      const { task } = core.query.tasks.get({ id: p.id });
      const wt = core.query.worktrees.forTask(task.id);
      return {
        branch: wt?.branch ?? null,
        baseSha: wt?.baseSha ?? null,
        mergedSha: wt?.mergedSha ?? null,
        items: core.query.worktrees.commits(task.id).map((c) => ({
          sha: c.sha,
          runId: c.runId === null ? null : RunIdSchema.parse(c.runId),
          createdAt: c.createdAt,
        })),
      };
    },
    'task.brief': (p) => d.core().query.tasks.brief(p),
    'task.verify': (p, h) => {
      if (h.opts.dryRun === true)
        throw new CaptainError('validation', 'task.verify has no dry run: it runs checks');
      return d.verify().verify(p.id, p.model, p.verifiers);
    },
    'verdict.record': (p, h) => {
      if (h.caller.run === null)
        throw new CaptainError('forbidden', 'verdict.record is for verifiers');
      return { verdict: d.verify().recordFromVerifier(h.caller.run.id, p) };
    },
    'verdict.list': (p) => ({ items: d.core().query.verdicts.list(p.taskId) }),
    'code.diff': (p) => code().diff(p),
    'code.read': (p) => code().read(p),
    'code.tree': (p) => code().tree(p),
    'code.search': (p) => code().search(p),
    'plan.approve': async (p, h) => {
      // The perm table lets a leader approve within its subtree; the top-level plan stays a person's
      // call (or Captain's on their behalf), so a leader cannot approve its own task's plan.
      const own = h.caller.run?.taskId ?? null;
      if (h.caller.kind === 'leader' && own !== null) {
        const { task } = d.core().query.tasks.get({ id: p.id });
        if (task.id === own) {
          throw new CaptainError(
            'forbidden',
            'plan.approve: a leader approves drafts below its task, not its own plan',
            'ask the user (capi ask new) to approve this plan',
          );
        }
      }
      // Approval makes the tree runnable: settle its repository now, not at its first start.
      await d.worktrees().requireRepo({ taskId: p.id });
      return run(d.core().cmd.plans.approve(ctx(h), p), h);
    },
    'plan.get': (p) => d.core().query.plans.get(p),
    'plan.setProse': (p, h) => run(d.core().cmd.plans.setProse(ctx(h), p), h),
    'comment.add': (p, h) => run(d.core().cmd.comments.add(ctx(h), p), h),
    'comment.reply': (p, h) => run(d.core().cmd.comments.reply(ctx(h), p), h),
    'comment.resolve': (p, h) => run(d.core().cmd.comments.resolve(ctx(h), p), h),
    'comment.reopen': (p, h) => run(d.core().cmd.comments.reopen(ctx(h), p), h),
    'comment.list': (p) => ({ threads: d.core().query.comments.list(p) }),
    'plan.submit': (p, h) => {
      if (h.opts.dryRun === true)
        throw new CaptainError('validation', 'plan.submit has no dry run');
      const out = d.planReviews().submit(p.id, p.note, ctx(h).actor);
      if (out.ask.taskId !== null) void d.planCheck().afterSubmit(out.ask.taskId, ctx(h).actor);
      return out;
    },
    'plan.check': (p, h) => {
      if (h.opts.dryRun === true)
        throw new CaptainError('validation', 'plan.check has no dry run: it starts a reviewer');
      return d.planCheck().check(p.id, p.model, ctx(h).actor);
    },
    'plan.finding': (p, h) => {
      if (h.caller.run === null)
        throw new CaptainError('forbidden', 'plan.finding is for plan checkers');
      return d.planCheck().finding(h.caller.run.id, p);
    },
    'plan.checked': (p, h) => {
      if (h.caller.run === null)
        throw new CaptainError('forbidden', 'plan.checked is for plan checkers');
      return d.planCheck().checked(h.caller.run.id, p.summary);
    },
    'plan.pick': (p, h) => {
      // Like plan.approve: the split of a top-level task is the person's pick, not its leader's.
      const own = h.caller.run?.taskId ?? null;
      if (h.caller.kind === 'leader' && own !== null) {
        const { task } = d.core().query.tasks.get({ id: p.id });
        if (task.parentId === own) {
          throw new CaptainError(
            'forbidden',
            'plan.pick: the options for your own task are the user’s to pick',
            'ask the user (capi ask new) to pick one',
          );
        }
      }
      return run(d.core().cmd.plans.pick(ctx(h), p), h);
    },
    // §5.9: live runs block it (core checks); dirty worktrees block it unless --force.
    'task.archive': async (p, h) => {
      if (p.stopRuns === true && h.opts.dryRun !== true) await stopSubtreeRuns(d, p.id);
      const wts = d.worktrees();
      const state = await wts.inspect(p.id);
      Worktrees.refuseDirty(state, p.force);
      const archived = run(d.core().cmd.tasks.archive(ctx(h), p), h).archived.length;
      const worktreesRemoved =
        h.opts.dryRun === true
          ? state.live.length
          : await wts.removeSubtree(state, p.force === true);
      return { archived, worktreesRemoved };
    },
    'task.unarchive': (p, h) => ({
      restored: run(d.core().cmd.tasks.unarchive(ctx(h), p), h).restored.length,
    }),

    // §5.9: core deletes rows and purges events in one transaction; directories and branches go after.
    'task.delete': async (p, h) => {
      const state = await d.worktrees().inspect(p.id);
      // Which repository it is matters when the workspace holds many (Luke's ~/repos). Read before
      // the delete: afterwards the task is gone.
      const repo = state.repo ?? (await d.worktrees().repoOfTree(p.id));
      const dir = d.worktrees().plainPathOf(p.id);
      // A tree without a repository keeps its work only in its directory (§15.2): files there
      // count like uncommitted work.
      const withPlain =
        state.plain !== null && state.plain.files.length > 0
          ? { ...state, dirty: [...state.dirty, state.plain] }
          : state;
      if (h.opts.dryRun !== true) Worktrees.refuseDirty(withPlain, p.force);
      // Merged branches hold nothing the default branch lacks; unmerged ones only with --delete-branches.
      const deleteBranches = (
        p.deleteBranches === true ? [...state.merged, ...state.unmerged] : state.merged
      ).map((b) => branchTarget(state.repo, b));
      const r = run(d.core().cmd.tasks.delete(ctx(h), { id: p.id, deleteBranches }), h);
      const bytesFreed = await d.runs().logBytes(r.logPaths);
      if (h.opts.dryRun !== true && r.cleanupJobId !== null) await d.cleanup(r.cleanupJobId);
      if (h.opts.dryRun !== true && state.plain !== null) {
        await d.worktrees().removePlain(state.plain.path);
      }
      // PRs arrive with the GitHub source (M2 line F).
      return {
        tasks: r.tasks,
        runs: r.runs,
        bytesFreed,
        dirtyWorktrees: withPlain.dirty.map((w) => w.path),
        unmergedBranches: p.deleteBranches === true ? [] : state.unmerged,
        openPrs: [],
        repo,
        dir,
      };
    },

    'ask.create': (p, h) => asks.create(h.caller, ctx(h), p),
    'ask.list': (p) => d.core().query.asks.list(p),
    'ask.trees': (p) => d.core().query.asks.trees(p),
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
      const role = p.role ?? 'worker';
      // One worker per task at a time (Mac mini 12/16: Captain started leaves the scheduler had
      // just started, and two workers edited one worktree). A leader or verifier may join it.
      const busy = d
        .core()
        .query.runs.list({ taskId: task.id, states: UNFINISHED, limit: 50 })
        .items.find((r) => r.role === role && role === 'worker');
      if (busy !== undefined) {
        throw new CaptainError(
          'conflict',
          `${task.id} already has a worker running (${busy.id})`,
          `talk to it with capi run send ${busy.id}, or stop it first`,
          { runId: busy.id },
        );
      }
      d.limits.spawn(h.caller);
      const brief = p.brief ?? d.core().query.tasks.brief({ id: task.id }).brief;
      const effort = p.effort ?? task.effort;
      const run = await d.runs().startRun(
        {
          taskId: task.id,
          role,
          brief,
          model: p.model ?? task.model ?? d.defaultModel,
          ...(effort === null ? {} : { effort }),
        },
        h.caller.actor,
      );
      return { run };
    },
    'run.signal': async (p, { caller, signal }) => {
      if (caller.run === null)
        throw new CaptainError('forbidden', 'run.signal is for agent runs only');
      const events = d.runs().ingestHook(caller.run.id, p.event, p.payload, p.at);
      // A permission request waits here for the person's decision; its hook prints the reply.
      const approval = events.find((e) => e.t === 'needs_approval');
      if (approval === undefined) return {};
      const reply = await d.runs().awaitApproval(caller.run.id, approval.requestId, signal);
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
    'run.cost': (p) => d.core().query.runs.cost(p),
    'run.screen': (p) => d.runs().screen(p.id, p.lines),
    'run.log': (p) => readLogChunk(d.runs().logPathOf(p.id), p.offset, p.limit),
    'run.keyframes': async (p) => ({
      keyframes: (await listKeyframes(keyframeDirOf(d.runs().logPathOf(p.id)))).map(
        ({ offset, cols, rows, takenAt }) => ({ offset, cols, rows, takenAt }),
      ),
    }),
    'run.keyframe': async (p) => ({
      keyframe: await readKeyframe(keyframeDirOf(d.runs().logPathOf(p.id)), p.at),
    }),

    'captain.status': () => d.captain().status(),
    'captain.send': (p) => d.captain().send(p.text),
    'captain.say': (p, { caller }) => {
      if (caller.run === null) throw new CaptainError('forbidden', 'captain.say is for Captain');
      return d.captain().say(caller.run.id, p.text);
    },
    'captain.history': (p) => d.captain().history(p),
    'captain.raw': (p) => d.captain().raw(p),
    'captain.terminal': (p) => d.captain().terminal(p.on),
    'captain.checkpoint': (p, { caller }) => d.captain().checkpoint(caller.run?.id ?? null, p),
    'captain.prime': () => d.captain().prime(),
    'source.add': (p, h) => d.sources().add(ctx(h), p),
    'source.list': () => ({ items: d.sources().list() }),
    'source.set': (p, h) => d.sources().set(ctx(h), p),
    'source.remove': (p, h) => d.sources().remove(ctx(h), p),
    'source.poll': (p, h) => d.sources().poll(p.source, { dryRun: h.opts.dryRun === true }),
    'source.item': (p) => d.core().query.sources.item(p),
    'source.pr': (p) => d.sources().pr(p.pr),

    'watch.add': (p, h) => d.subscriptions().add(ctx(h), p),
    'watch.list': (p) => d.subscriptions().list(p),
    'watch.remove': (p, h) => d.subscriptions().remove(ctx(h), p),
    'watch.test': (p) => d.subscriptions().test(p),
  };
}

/** `--stop-runs`: stop every active run in the subtree before archiving it. */
async function stopSubtreeRuns(d: HandlerDeps, ref: string): Promise<void> {
  const { nodes } = d.core().query.tasks.tree({ rootId: ref, depth: 32, includeArchived: true });
  const ids = new Set<string>(nodes.map((n) => n.id));
  for (const r of d.core().query.runs.active()) {
    if (r.taskId !== null && ids.has(r.taskId)) await d.runs().stopRun(r.id);
  }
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
      } else if (c.kind === 'ask') {
        const ask = core.query.asks.get(c.id).ask;
        if (c.states.includes(ask.state)) return { outcome: 'met', index, cursor };
      } else {
        // Trials (protocol 1.19) exist only in the Rust daemon.
        throw new CaptainError('not_found', `no trial ${c.id}`);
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
