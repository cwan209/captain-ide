import {
  agentSetupFor,
  loadAgentConfig,
  verifyCommandsFor,
  type AgentSetup,
} from '../agentConfig.ts';
import { ConnectorsService } from '../domains/connectors/service.ts';
import { realpathSync } from 'node:fs';
import { mkdir, unlink } from 'node:fs/promises';
import { join } from 'node:path';
import { createCore, openDb, type Core } from '@captain/core';
import { CaptainError, type DaemonPhase, type Role, type TaskId } from '@captain/protocol';
import { Bus } from '../bus.ts';
import { createClock, type Clock } from '../clock.ts';
import { keyframeEveryMsFrom, type DaemonConfig } from '../config.ts';
import { Scheduler } from '../domains/scheduler/index.ts';
import { Leaders } from '../domains/scheduler/leaders.ts';
import { FinishedTasks } from '../domains/scheduler/finished.ts';
import { LeaderQuestions } from '../domains/scheduler/leaderQuestions.ts';
import { WorkerHandover } from '../domains/scheduler/workerHandover.ts';
import { CommentRouting } from '../domains/plans/comments.ts';
import { PlanReviews } from '../domains/plans/reviews.ts';
import { PlanCheckService } from '../domains/plans/check.ts';
import { VerifyService } from '../domains/verify/index.ts';
import {
  createGitDomain,
  git as runGit,
  Integration,
  runGh,
  ShipTrees,
  type GitDomain,
} from '../domains/git/index.ts';
import { createCaptainDomain, type CaptainDomain } from '../domains/captain/index.ts';
import {
  createRunsDomain,
  replaySpool,
  type RunsDomain,
  type RunsDomainOptions,
} from '../domains/runs/index.ts';
import { AsksService } from '../domains/asks/service.ts';
import {
  brokenSourceAsk,
  createSourcesDomain,
  seedGithubWatch,
  type SourcesDomain,
} from '../domains/sources/index.ts';
import { PrLinks, SubscriptionsService } from '../domains/subscriptions/index.ts';
import { ReplyStylePolicy, resolveReplyStyle } from '../domains/policies/index.ts';
import { errorFields, type Logger } from '../log.ts';
import { createDispatcher } from '../server/dispatch.ts';
import { createHandlers } from '../server/handlers.ts';
import { AgentLimits } from '../server/limits.ts';
import { loadOrCreateUserKey } from '../server/identity.ts';
import type { ConnectionDeps } from '../server/connection.ts';
import { createSocketServer, restrictSocket } from '../server/socketServer.ts';
import { WebAuth } from '../server/web/auth.ts';
import { WebConfirm } from '../server/web/confirm.ts';
import { startWebServer, type WebServer } from '../server/web/server.ts';
import { DbBackups } from './backup.ts';
import { acquireSocket, stillOwner } from './singleInstance.ts';

export interface Daemon {
  readonly phase: DaemonPhase;
  readonly epoch: number;
  readonly runs: RunsDomain;
  readonly git: GitDomain;
  readonly captain: CaptainDomain;
  readonly core: Core;
  readonly bus: Bus;
  readonly clock: Clock;
  /** Resolves with the exit code the process should use. */
  readonly done: Promise<number>;
  shutdown(reason: string, code?: number): Promise<number>;
}

export type StartOutcome =
  { started: true; daemon: Daemon } | { started: false; reason: 'another_daemon' };

export interface StartOptions {
  log: Logger;
  hostEnv: Readonly<Record<string, string | undefined>>;
  /** Overrides for tests (adapters, trust checks, timings). */
  runs?: Partial<Omit<RunsDomainOptions, 'core' | 'bus' | 'log' | 'epoch'>>;
  ownerCheckMs?: number;
  clock?: Clock;
}

/** Filled in once the DB is open; until then only system.status answers (with phase `starting`). */
interface Live {
  core: Core;
  runs: RunsDomain;
  git: GitDomain;
  captain: CaptainDomain;
  sources: SourcesDomain;
  subscriptions: SubscriptionsService;
  verify: VerifyService;
  backups: DbBackups;
  planReviews: PlanReviews;
  planCheck: PlanCheckService;
}

/**
 * Startup order (§7.2): single instance (the socket) → open DB and migrate → epoch → serve status
 * and hooks only → replay spooled hooks → reconcile → serve everything.
 */
export async function startDaemon(config: DaemonConfig, opts: StartOptions): Promise<StartOutcome> {
  const log = opts.log;
  for (const dir of [config.home, config.runsDir, config.spoolDir, config.logsDir]) {
    await mkdir(dir, { recursive: true, mode: 0o700 });
  }
  const userKey = await loadOrCreateUserKey(config.userKeyPath);
  const bus = new Bus();
  const clock = opts.clock ?? createClock();
  let phase: DaemonPhase = 'starting';
  let epoch = 0;
  let live: Live | null = null;
  const need = (): Live => {
    if (live === null)
      throw new CaptainError('daemon_unavailable', 'daemon is starting', 'retry in a few seconds');
    return live;
  };
  const startedAt = new Date().toISOString();
  const webAuth = new WebAuth({ path: join(config.home, 'web-sessions.json') });
  const webConfirm = new WebConfirm();
  let web: WebServer | null = null;
  let connectors: ConnectorsService | null = null;
  const needConnectors = (): ConnectorsService => {
    if (connectors === null)
      throw new CaptainError('daemon_unavailable', 'the daemon is still starting');
    return connectors;
  };

  const dispatcher = createDispatcher(
    createHandlers({
      core: () => need().core,
      runs: () => need().runs.service,
      worktrees: () => need().git.worktrees,
      sources: () => need().sources.service,
      subscriptions: () => need().subscriptions,
      verify: () => need().verify,
      planReviews: () => need().planReviews,
      planCheck: () => need().planCheck,
      backups: () => need().backups,
      cleanup: (jobId) => runCleanups(need(), jobId),
      captain: () => need().captain.service,
      connectors: needConnectors,
      clock,
      testMode: config.test,
      limits: new AgentLimits(config.agentLimits, clock.nowMs),
      bus,
      log,
      defaultModel: config.defaultModel,
      web: {
        auth: webAuth,
        confirm: webConfirm,
        port: () => web?.port ?? null,
        confirmPort: () => web?.confirmPort ?? null,
      },
      status: () => ({
        buildHash: config.buildHash,
        daemonEpoch: epoch,
        phase,
        pid: process.pid,
        startedAt,
        liveRuns: live === null ? 0 : live.runs.service.liveCount(),
      }),
    }),
    () => phase,
    log,
    {
      task: (ref) => need().core.query.tasks.get({ id: ref }).task,
      taskOfRun: (ref) => need().core.query.runs.get({ id: ref }).run.taskId,
      routeOfAsk: (ref) => need().core.query.asks.get(ref).ask.routeTo,
      taskOfWatch: (ref) => need().core.query.sources.watch(ref).taskId,
      taskOfThread: (ref) => need().core.query.comments.taskOfThread(ref),
    },
  );
  const connectionDeps: ConnectionDeps = {
    dispatcher,
    identity: {
      userKey,
      verifyRunToken: (id, token) =>
        live === null ? null : live.runs.service.verifyToken(id, token),
    },
    terminal: {
      attach: (...a) => need().runs.terminal.attach(...a),
      input: (...a) => need().runs.terminal.input(...a),
      resize: (...a) => {
        need().runs.terminal.resize(...a);
      },
      setTakenOver: (...a) => {
        need().runs.terminal.setTakenOver(...a);
      },
      has: (...a) => need().runs.terminal.has(...a),
    },
    events: {
      read: (since) => need().core.query.events.read({ since, limit: 1000 }),
      onCommitted: (fn) => bus.on('core.events', fn),
    },
    buildHash: config.buildHash,
    daemonEpoch: () => epoch,
    log,
  };
  const server = createSocketServer(connectionDeps);

  const acquired = await acquireSocket(server, config.socketPath);
  if (!acquired.ok) {
    server.close();
    return { started: false, reason: 'another_daemon' };
  }
  await restrictSocket(config.socketPath);

  // Migrations run inside openDb, after it copies an existing database aside (§7.2 step 1).
  const db = openDb(config.dbPath, {
    backupsDir: config.backupsDir,
    onBackup: (b) => {
      log.info('database copied before migrating', { path: b.path, fromVersion: b.schemaVersion });
    },
  });
  const core = createCore(db);
  const startOut = core.cmd.meta.startDaemon(
    { actor: 'system', now: clock.now() },
    { version: config.buildHash },
  );
  epoch = startOut.result.epoch;
  // §7.5: a crash loop (3 in a minute) resumes nothing and schedules nothing until a clean restart.
  const since = clock.nowMs() - config.crashLoop.windowMs;
  const safeMode =
    startOut.result.afterCrash &&
    startOut.result.recentCrashes.filter((t) => Date.parse(t) >= since).length >=
      config.crashLoop.count;
  if (startOut.result.afterCrash) log.warn('previous daemon crashed', { epoch, safeMode });
  bus.emit('core.events', startOut.events);
  // git removes worktrees, runs owns Claude trust: wired here so neither imports the other (§4.4).
  const late: { runs?: RunsDomain } = {};
  const git = createGitDomain({
    core,
    workspace: config.workspace,
    worktreesDir: config.worktreesDir,
    log,
    gitEnv: opts.hostEnv,
    onWorktreeRemoved: async (path) => {
      await late.runs?.revokeTrust(path);
    },
    // Read when a branch is cut or merged, so changing it in config.json needs no restart.
    integration: () => loadAgentConfig(config.home).config.git?.integration ?? 'tree',
  });
  // Read once at start, like the rest of the config; secrets are read at each spawn.
  const agentCfg = loadAgentConfig(config.home);
  if (agentCfg.error !== undefined)
    log.warn('config.json has problems; those sections are ignored', { error: agentCfg.error });
  const conn = new ConnectorsService({
    home: config.home,
    log: log.child({ domain: 'connectors' }),
    port: () => web?.port ?? null,
    runRole: (token) => core.query.runs.byToken(token)?.role ?? null,
  });
  connectors = conn;
  const agentSetup = (role: Role, runToken: string): AgentSetup => {
    const { skipped, ...setup } = agentSetupFor(agentCfg.config, role, config.home);
    for (const s of skipped) log.warn('MCP server left out of a run', { role, ...s });
    const viaProxy = conn.serversFor(role, runToken);
    if (Object.keys(viaProxy).length === 0) return setup;
    // config.json wins on a name clash: it is the person's explicit, file-level choice.
    return {
      ...setup,
      mcpServers: { ...viaProxy, ...setup.mcpServers },
      mcpAutoApprove: { ...conn.autoApproveFor(Object.keys(viaProxy)), ...setup.mcpAutoApprove },
    };
  };
  const runs = createRunsDomain({
    agentSetup,
    core,
    runsDir: config.runsDir,
    worktreesDir: config.worktreesDir,
    backupsDir: config.backupsDir,
    home: config.home,
    socketPath: config.socketPath,
    capPath: config.capPath,
    agentPath: config.claudePath,
    hostEnv: opts.hostEnv,
    bus,
    log,
    epoch: () => epoch,
    clock,
    taskCwd: async (taskId) => (await git.worktrees.place(taskId)).path,
    isPlainTask: (taskId) => git.worktrees.isPlain(taskId),
    treeDirs: (taskId) => git.worktrees.treeDirs(taskId),
    // A plain directory has no git of its own; one that encloses it must not become writable.
    gitCommonDir: async (cwd) =>
      git.worktrees.isPlainPath(cwd) ? undefined : git.worktrees.commonDir(cwd),
    localOriginDir: async (cwd) =>
      git.worktrees.isPlainPath(cwd) ? undefined : git.worktrees.localOriginDir(cwd),
    sandbox: config.sandbox,
    approvalWaitMs: config.approvalWaitMs,
    keyframeEveryMs: keyframeEveryMsFrom(
      config.terminal.keyframeEveryMs,
      agentCfg.config.terminal?.keyframeEveryMin,
    ),
    ...(config.fakeAgent === undefined
      ? {}
      : { fakeAgent: { entry: config.fakeAgent, nodePath: process.execPath } }),
    ...opts.runs,
  });
  late.runs = runs;
  const captain = createCaptainDomain({
    core,
    runs: runs.service,
    bus,
    log,
    home: config.home,
    workspace: config.workspace,
    model: config.captainModel,
    checkpointEveryMs: config.checkpointEveryMs,
    checkpointAtCtxPct: config.checkpointAtCtxPct,
    askTtlMs: config.captainAskTtlMs,
    schedulerOn: config.scheduler.enabled,
    tickMs: config.captainTickMs,
    // The language the reply style check holds Captain to goes in its system prompt from the start.
    replyLanguage: () => {
      const s = resolveReplyStyle(loadAgentConfig(config.home).config.replyStyle, {
        test: config.test,
      });
      return s.enabled && s.roles.includes('captain') ? s.language : null;
    },
  });
  const routing = new AsksService({ core: () => core, runs: () => runs.service, bus, log });
  routing.start();
  const subscriptions = new SubscriptionsService({
    core: () => core,
    runs: () => runs.service,
    leaderFor: (taskId) => routing.leaderFor(taskId),
    bus,
    log: log.child({ domain: 'subscriptions' }),
    coalesceMs: config.coalesceMs,
    minWakeIntervalMs: config.wakeMinIntervalMs,
    escalateMs: config.escalateMs,
    headOf: (taskId) => git.worktrees.head(taskId as TaskId),
  });
  const prLinks = new PrLinks({
    core: () => core,
    bus,
    log: log.child({ domain: 'prs' }),
    // `verify` is made below; it exists by the time a PR can merge. Same switch as an agent's hand-over.
    ...(config.verify.auto ? { verify: (taskId: TaskId) => verify.verify(taskId) } : {}),
  });
  const sources = createSourcesDomain({
    core: () => core,
    bus,
    log,
    hostEnv: opts.hostEnv,
    onBroken: (source, error) => {
      const out = core.cmd.asks.create(
        { actor: `source:${source.id}`, now: new Date().toISOString() },
        { kind: 'event', routeTo: 'user', body: brokenSourceAsk(source, error) },
      );
      bus.emit('core.events', out.events);
    },
  });
  // Set once the verify service exists; leaders only call it later, from a scheduler pass.
  let verifyRef: VerifyService | null = null;
  const leaderQuestions = new LeaderQuestions({
    core: () => core,
    bus,
    log: log.child({ domain: 'leader-questions' }),
    now: () => clock.now(),
  });
  const workerHandover = new WorkerHandover({
    core: () => core,
    bus,
    log: log.child({ domain: 'worker-handover' }),
    now: () => clock.now(),
    sendToRun: (id, text) => runs.service.sendToRun(id, text, 'system'),
  });
  const scheduler = new Scheduler({
    leaders: new Leaders({
      core: () => core,
      startRun: (req, actor) => runs.service.startRun(req, actor),
      sendToRun: (id, text) => runs.service.sendToRun(id, text, 'system'),
      // Their job is over: ending them is a normal exit, not a kill (#103 Mac mini).
      stopRun: (id) => runs.service.stopRun(id, { finished: true }),
      now: () => clock.now(),
      defaultModel: config.defaultModel,
      bus,
      log: log.child({ domain: 'leaders' }),
      ...(config.verify.auto
        ? {
            verifyTree: (rootId: TaskId) => {
              if (verifyRef === null) return Promise.reject(new Error('verify not started'));
              return verifyRef.verify(rootId);
            },
          }
        : {}),
    }),
    core: () => core,
    startRun: (req, actor) => runs.service.startRun(req, actor),
    now: () => clock.now(),
    defaultModel: config.defaultModel,
    bus,
    log: log.child({ domain: 'scheduler' }),
    config: config.scheduler,
  });
  const ship = new ShipTrees({
    core: () => core,
    worktrees: git.worktrees,
    bus,
    log: log.child({ domain: 'ship' }),
    now: () => clock.now(),
    mode: () =>
      config.autoPr ? (loadAgentConfig(config.home).config.git?.pullRequest ?? 'draft') : 'off',
    gh: (args, o) => runGh(args, { ...o, env: opts.hostEnv }),
    git: (cwd, args) => runGit(cwd, args, { env: opts.hostEnv }),
  });
  const integration = new Integration({
    core: () => core,
    worktrees: git.worktrees,
    bus,
    log: log.child({ domain: 'integration' }),
    now: () => clock.now(),
    routeFor: (taskId) => {
      const leader = routing.leaderFor(taskId);
      return leader === null ? 'user' : (`leader:${leader.id}` as const);
    },
    startRun: (req, actor) => runs.service.startRun(req, actor),
    defaultModel: config.defaultModel,
  });
  const finished = new FinishedTasks({
    core: () => core,
    // Their job is over: ending them is a normal exit, not a kill (#103 Mac mini).
    stopRun: (id) => runs.service.stopRun(id, { finished: true }),
    bus,
    log: log.child({ domain: 'finished' }),
  });
  const commentRouting = new CommentRouting({
    core: () => core,
    bus,
    log: log.child({ domain: 'plan-comments' }),
    // The person's comments in a daemon-written message: starts Captain if needed, folded in the dock.
    tellCaptain: (text) => captain.service.relay(text),
    sendToRun: async (id, text) => {
      await runs.service.sendToRun(id, text, 'user');
    },
    leaderFor: (taskId) => routing.leaderFor(taskId),
    ...(config.commentBatchMs === undefined ? {} : { batchMs: config.commentBatchMs }),
  });
  const planReviews = new PlanReviews({
    core: () => core,
    noteCaptain: (text) => captain.service.notify('system', text),
    onSentBack: (rootId) => {
      commentRouting.discardFor(rootId);
    },
    bus,
    log: log.child({ domain: 'plan-reviews' }),
    now: () => clock.now(),
    // The person's note in a daemon-written message: starts Captain if it is off; with Captain open
    // in a terminal it waits in the backlog instead.
    tellCaptain: (text) => captain.service.relay(text),
  });
  const verify: VerifyService = new VerifyService({
    core: () => core,
    startRun: (req, actor) => runs.service.startRun(req, actor),
    sendToRun: (id, text) => runs.service.sendToRun(id, text, 'system'),
    // Their job is over: ending them is a normal exit, not a kill (#103 Mac mini).
    stopRun: (id) => runs.service.stopRun(id, { finished: true }),
    worktreeOf: async (taskId) => {
      const place = await git.worktrees.place(taskId);
      return place.kind === 'git'
        ? { path: place.path, baseSha: place.baseSha, repo: place.repo }
        : { path: place.path, baseSha: null, repo: null };
    },
    worktreeState: async (taskId) => git.worktrees.stateOf(await git.worktrees.place(taskId)),
    restoreWorktree: async (taskId, before) =>
      git.worktrees.restore(await git.worktrees.place(taskId), before),
    routeFor: (taskId) => {
      const leader = routing.leaderFor(taskId);
      return leader === null ? 'user' : (`leader:${leader.id}` as const);
    },
    // Read at each verification, so a changed config.json applies without a restart.
    // A tree without a repository has no build or tests to run (§15.2): the verifier judges alone.
    commands: (repo) =>
      repo === null
        ? []
        : verifyCommandsFor(
            loadAgentConfig(config.home).config,
            config.workspace,
            repo,
            realpathSync,
          ),
    bus,
    log: log.child({ domain: 'verify' }),
    now: () => clock.now(),
    model: config.verify.model,
    auto: config.verify.auto,
    commandTimeoutMs: config.verify.commandTimeoutMs,
  });
  verifyRef = verify;
  const planCheck = new PlanCheckService({
    core: () => core,
    startRun: (req, actor) => runs.service.startRun(req, actor),
    stopRun: (id) => runs.service.stopRun(id, { finished: true }),
    sendToRun: (id, text) => runs.service.sendToRun(id, text, 'system'),
    tellCaptain: (text) => captain.service.notify('system', text),
    findingsHint: (taskId) =>
      `Read them: \`capi comment list --root-id ${taskId} --state open\` (author = the checker run, label = kind).`,
    captainDraft: (taskId) => planReviews.captainDraft(taskId),
    placeOf: async (taskId) => {
      const place = await git.worktrees.place(taskId);
      return { path: place.path, plain: place.kind === 'plain' };
    },
    openFindings: (taskId) =>
      core.query.comments
        .list({ rootId: taskId, state: 'open' })
        .filter((t) => t.label !== null && t.comments[0]?.author.startsWith('run:') === true)
        .map((t) => ({ taskId: t.taskId, kind: t.label ?? '', body: t.comments[0]?.body ?? '' })),
    // A #161 comment thread authored by the checker run: not routed to agents (only the user's are).
    addFinding: (runId, f) => {
      const out = core.cmd.comments.add(
        { actor: `run:${runId}`, now: clock.now() },
        {
          taskId: f.taskId,
          field: f.field,
          ...(f.quote === undefined ? {} : { quote: f.quote }),
          body: f.body,
          label: f.kind,
        },
      );
      bus.emit('core.events', out.events);
    },
    bus,
    log: log.child({ domain: 'plan-check' }),
    now: () => clock.now(),
    model: config.verify.model,
    onSubmit: config.planCheckOnSubmit,
  });
  const replyStyle = new ReplyStylePolicy({
    bus,
    log: log.child({ domain: 'policies' }),
    // Read at each turn, so a changed config.json applies without a restart.
    settings: () =>
      resolveReplyStyle(loadAgentConfig(config.home).config.replyStyle, { test: config.test }),
    runOf: (id) => {
      try {
        return runs.service.get(id);
      } catch {
        return null;
      }
    },
    // Captain's goes through its dock, which records it as a system row the person sees.
    remind: async (run, text) => {
      if (run.role === 'captain') await captain.service.notify('system', text);
      else await runs.service.sendToRun(run.id, text, 'system');
    },
    record: (run, violations, reminded) => {
      if (run.taskId === null) return;
      const out = core.cmd.tasks.log(
        { actor: 'system', now: clock.now() },
        {
          id: run.taskId,
          kind: 'note',
          text: `reply style (${run.role} ${run.id}): ${violations.map((v) => v.rule).join(', ')}${reminded ? '; reminded' : ''}`,
        },
      );
      bus.emit('core.events', out.events);
    },
    nowMs: () => clock.nowMs(),
  });
  // Also in safe mode: the person can still talk to Captain there.
  replyStyle.start();
  const backups = new DbBackups({
    db,
    dir: config.backupsDir,
    config: config.dbBackup,
    clock,
    log: log.child({ domain: 'backup' }),
  });
  live = {
    core,
    runs,
    git,
    captain,
    sources,
    subscriptions,
    verify,
    backups,
    planReviews,
    planCheck,
  };
  log.info('socket open; replaying spool and reconciling', {
    socket: config.socketPath,
    epoch,
    pid: process.pid,
  });

  let resolveDone: (code: number) => void = () => undefined;
  const done = new Promise<number>((r) => {
    resolveDone = r;
  });
  let stopping: Promise<number> | null = null;

  const shutdown = (reason: string, code = 0): Promise<number> => {
    stopping ??= (async () => {
      log.info('shutting down', { reason });
      phase = 'draining';
      clearInterval(ownerTimer);
      server.close();
      await web?.close();
      replyStyle.stop();
      await captain.stop();
      sources.stop();
      subscriptions.stop();
      prLinks.stop();
      scheduler.stop();
      leaderQuestions.stop();
      workerHandover.stop();
      finished.stop();
      planReviews.stop();
      planCheck.stop();
      commentRouting.stop();
      integration.stop();
      ship.stop();
      verify.stop();
      routing.stop();
      await runs.stop('shutdown');
      await backups.stop();
      core.cmd.meta.cleanExit({ actor: 'system', now: clock.now() }, { epoch });
      db.close();
      // Never unlink a socket another daemon has bound in our place.
      if ((await stillOwner(config.socketPath, acquired.inode)) === 'yes') {
        await unlink(config.socketPath).catch(() => undefined);
      }
      resolveDone(code);
      return code;
    })();
    return stopping;
  };

  const ownerTimer = setInterval(() => {
    void stillOwner(config.socketPath, acquired.inode).then((s) => {
      if (s === 'replaced') void shutdown('socket taken over by another daemon', 0);
      // Deleted under us: nobody can reach us; exit non-zero so launchd restarts and rebinds.
      if (s === 'missing') void shutdown('socket file removed', 1);
    });
  }, opts.ownerCheckMs ?? 2000);
  ownerTimer.unref();

  try {
    const replayed = await replaySpool(
      config.spoolDir,
      (runId, event, payload, at) => {
        runs.service.ingestHook(runId, event, payload, at);
      },
      log,
    );
    const rec = await runs.reconcile({ resume: !safeMode });
    log.info('reconciled', { spooledSignals: replayed, ...rec });
  } catch (err) {
    log.error('startup reconciliation failed', errorFields(err));
  }
  await reportOrphans(live, log, bus).catch((err: unknown) => {
    log.error('orphan scan failed', errorFields(err));
  });
  if (safeMode) {
    phase = 'safe_mode';
    log.error('crash loop: safe mode, nothing resumed or scheduled; restart cleanly to leave it');
  } else {
    phase = 'ready';
    runs.startReaper();
    if (config.githubWatch)
      await seedGithubWatch(core, bus, log, join(config.home, 'sources.seeded'));
    // PR links first: a PR seen for the first time with a problem (a conflict) must be attached
    // to its task before the same observation is matched, or only the global ask sees it (12/17).
    prLinks.start();
    subscriptions.start();
    sources.start();
    scheduler.start();
    leaderQuestions.start();
    if (config.workerHandover) workerHandover.start();
    finished.start();
    planReviews.start();
    planCheck.start();
    commentRouting.start();
    integration.start();
    ship.start();
    verify.start();
    backups.start();
    if (config.webPort !== null) {
      // A taken port costs the browser version, not the daemon (§9.4).
      web = await startWebServer({
        port: config.webPort,
        uiDir: config.uiDir,
        auth: webAuth,
        connection: connectionDeps,
        // The next port: a second origin the app's page cannot script (§22.6).
        confirm: { store: webConfirm, port: config.webPort === 0 ? 0 : config.webPort + 1 },
        connectors: {
          callback: (params) => conn.callback(params),
          proxy: (name, req, res) => conn.proxy(name, req, res),
        },
        log,
      }).catch((err: unknown) => {
        log.warn('browser version not started', errorFields(err));
        return null;
      });
      if (web !== null)
        log.info('browser version listening', { port: web.port, confirmPort: web.confirmPort });
    }
    log.info('ready');
    // Captain resumes its own run (runs.reconcile leaves it out); in safe mode the next message
    // in the dock starts it instead.
    captain.recover().catch((err: unknown) => {
      log.error('captain recovery failed', errorFields(err));
    });
  }
  // Deletes that committed before a crash still owe their file removal (§5.9 step 3).
  runCleanups(live, undefined).catch((err: unknown) => {
    log.error('cleanup retry failed', errorFields(err));
  });

  return {
    started: true,
    daemon: {
      get phase() {
        return phase;
      },
      get epoch() {
        return epoch;
      },
      runs,
      git,
      captain,
      core,
      bus,
      clock,
      done,
      shutdown,
    },
  };
}

/** Files are the runs domain's, worktrees and branches the git domain's; each reports its items. */
async function runCleanups(live: Live, jobId: string | undefined): Promise<void> {
  await live.runs.service.runCleanups(jobId);
  for (const job of live.core.query.cleanup.pending()) {
    if (jobId !== undefined && job.id !== jobId) continue;
    const results = await live.git.worktrees.purge(job);
    if (results.length > 0)
      live.core.cmd.cleanup.report(
        { actor: 'system', now: new Date().toISOString() },
        { id: job.id, results },
      );
  }
}

const ORPHAN_ASK = 'Captain found files no task or run accounts for';

/**
 * Startup orphan scan (§5.9 step 4): list, never delete. One open ask at a time says what was
 * found; the person removes what they confirm with `capi orphans remove`.
 */
async function reportOrphans(live: Live, log: Logger, bus: Bus): Promise<void> {
  const runDirs = await live.runs.service.orphanRunDirs();
  const worktrees = await live.git.worktrees.orphans();
  const all = [...runDirs, ...worktrees];
  if (all.length === 0) return;
  log.warn('orphans found', { runDirs, worktrees });
  const open = live.core.query.asks.list({ state: 'open' }).items;
  if (open.some((a) => a.body.startsWith(ORPHAN_ASK))) return;
  const shown = all.slice(0, 20).map((p) => `- ${p}`);
  if (all.length > 20) shown.push(`- … and ${all.length - 20} more`);
  const out = live.core.cmd.asks.create(
    { actor: 'system', now: new Date().toISOString() },
    {
      body: `${ORPHAN_ASK} (${all.length}):\n${shown.join('\n')}\n\nNothing was deleted. Check them, then \`capi orphans list\` and \`capi orphans remove --params '{"paths":[…]}' --yes\` for the ones to go.`,
    },
  );
  bus.emit('core.events', out.events);
}
