import type { Db } from './db/types.ts';
import * as askCmd from './domains/asks/commands.ts';
import * as askQuery from './domains/asks/queries.ts';
import * as captainCmd from './domains/captain/commands.ts';
import * as captainQuery from './domains/captain/queries.ts';
import * as commentCmd from './domains/comments/commands.ts';
import * as commentQuery from './domains/comments/queries.ts';
import { taskOfThread } from './domains/comments/rows.ts';
import * as planCmd from './domains/plans/commands.ts';
import * as planQuery from './domains/plans/queries.ts';
import * as cleanupCmd from './domains/cleanup/commands.ts';
import { pendingJobs } from './domains/cleanup/rows.ts';
import * as metaCmd from './domains/meta/commands.ts';
import * as sourceCmd from './domains/sources/commands.ts';
import * as sourceQuery from './domains/sources/queries.ts';
import * as runCmd from './domains/runs/commands.ts';
import * as runQuery from './domains/runs/queries.ts';
import * as taskCmd from './domains/tasks/commands.ts';
import * as verdicts from './domains/verdicts/index.ts';
import * as taskQuery from './domains/tasks/queries.ts';
import { depthOf, subtreeIds } from './domains/tasks/rows.ts';
import * as worktreeCmd from './domains/worktrees/commands.ts';
import { allWorktrees, commitsOf, findWorktree, worktreesOf } from './domains/worktrees/rows.ts';
import { resolveId } from './sql.ts';
import { readEvents, lastSeq, tail } from './events/read.ts';
import { defaultEnv, type Command, type CommandOutput, type CoreEnv, type Ctx } from './tx.ts';

export { openDb, type Db, type OpenDbOptions } from './db/open.ts';
export {
  backupDb,
  backupBeforeMigrate,
  listBackups,
  parseBackupName,
  pruneBackups,
  DEFAULT_DAILY_KEEP,
  DEFAULT_PREMIGRATE_KEEP,
  type BackupInfo,
  type BackupKind,
} from './db/backup.ts';
export { migrate, schemaVersion } from './db/migrate.ts';
export { MIGRATIONS, type Migration } from './db/migrations/index.ts';
export { replay } from './events/replay.ts';
export {
  deriveNodes,
  schedulePositions,
  type SchedulePositions,
  displayStateOf,
  type DeriveInput,
  type RunBrief,
} from './domains/tasks/derive.ts';
export type { RunRecord } from './domains/runs/rows.ts';
export type { CleanupItem, CleanupJob, CleanupState } from './domains/cleanup/rows.ts';
export type { TaskCommit, WorktreeRecord } from './domains/worktrees/rows.ts';
export type { DeleteResult } from './domains/tasks/commands.ts';
export type {
  CreateRunParams,
  StartedParams,
  TransitionParams,
  UsageParams,
  UpdateRunParams,
  TouchParams,
} from './domains/runs/commands.ts';
export type { AddCommentParams } from './domains/comments/commands.ts';
export { planMarkdown } from './domains/plans/markdown.ts';
export { locate as locateQuote } from './domains/comments/anchor.ts';
export type { CreateAskParams } from './domains/asks/commands.ts';
export type { AddMessageParams, CheckpointParams } from './domains/captain/commands.ts';
export type { ObserveParams, ObservedItem } from './domains/sources/commands.ts';
export type { ItemState } from './domains/sources/rows.ts';
export type { Command, CommandOutput, CoreEnv, Ctx, EventInput, NewId } from './tx.ts';
export { command, stableStringify } from './tx.ts';

type Bound<C> =
  C extends Command<infer P, infer R> ? (ctx: Ctx, params: P) => CommandOutput<R> : never;
type BindAll<T> = { [K in keyof T]: Bound<T[K]> };

function bindAll<T extends Record<string, Command<never, unknown>>>(
  env: CoreEnv,
  cmds: T,
): BindAll<T> {
  const out: Record<string, unknown> = {};
  for (const [name, cmd] of Object.entries(cmds)) {
    out[name] = (ctx: Ctx, params: never) => cmd(env, ctx, params);
  }
  return out as BindAll<T>;
}

/**
 * The only door into core (§4.3): `cmd.*` are the write path, `query.*` read. Every command takes the
 * caller's Ctx (actor, clock, dryRun, idempotencyKey) and returns its result plus the events it
 * wrote, which the daemon publishes on its bus after the call returns.
 */
export function createCore(db: Db, env: Partial<Omit<CoreEnv, 'db'>> = {}) {
  const e: CoreEnv = { ...defaultEnv(db), ...env };
  return {
    db,
    cmd: {
      tasks: bindAll(e, {
        create: taskCmd.create,
        update: taskCmd.update,
        move: taskCmd.move,
        addDep: taskCmd.addDep,
        setLeader: taskCmd.setLeader,
        removeDep: taskCmd.removeDep,
        log: taskCmd.log,
        archive: taskCmd.archive,
        unarchive: taskCmd.unarchive,
        delete: taskCmd.remove,
      }),
      plans: bindAll(e, {
        approve: taskCmd.approve,
        pick: taskCmd.pick,
        setProse: planCmd.setProse,
      }),
      comments: bindAll(e, {
        add: commentCmd.add,
        reply: commentCmd.reply,
        resolve: commentCmd.resolve,
        reopen: commentCmd.reopen,
      }),
      verdicts: bindAll(e, { record: verdicts.record }),
      cleanup: bindAll(e, { report: cleanupCmd.report }),
      worktrees: bindAll(e, {
        record: worktreeCmd.record,
        markRemoved: worktreeCmd.markRemoved,
        markMerged: worktreeCmd.markMerged,
        recordCommits: worktreeCmd.recordCommits,
      }),
      runs: bindAll(e, {
        create: runCmd.create,
        started: runCmd.started,
        transition: runCmd.transition,
        usage: runCmd.usage,
        update: runCmd.update,
        touch: runCmd.touch,
      }),
      asks: bindAll(e, {
        create: askCmd.create,
        answer: askCmd.answer,
        decide: askCmd.decide,
        route: askCmd.route,
        reroute: askCmd.reroute,
        dismiss: askCmd.dismiss,
      }),
      captain: bindAll(e, {
        addMessage: captainCmd.addMessage,
        checkpoint: captainCmd.checkpoint,
      }),
      sources: bindAll(e, {
        add: sourceCmd.add,
        set: sourceCmd.set,
        remove: sourceCmd.remove,
        pollFailed: sourceCmd.pollFailed,
        observe: sourceCmd.observe,
        addWatch: sourceCmd.addWatch,
        removeWatch: sourceCmd.removeWatch,
        fired: sourceCmd.fired,
      }),
      meta: bindAll(e, {
        startDaemon: metaCmd.startDaemon,
        cleanExit: metaCmd.cleanExit,
        pruneIdempotency: metaCmd.pruneIdempotency,
      }),
    },
    query: {
      tasks: {
        get: bind(db, taskQuery.get),
        tree: bind(db, taskQuery.tree),
        history: bind(db, taskQuery.history),
        brief: bind(db, taskQuery.brief),
        nodes: () => taskQuery.nodes(db),
        depth: (ref: string) => depthOf(db, resolveId(db, 'task', ref)),
      },
      runs: {
        get: bind(db, runQuery.get),
        list: bind(db, runQuery.list),
        cost: bind(db, runQuery.cost),
        active: () => runQuery.active(db),
        byToken: bind(db, runQuery.byToken),
        record: bind(db, runQuery.record),
      },
      asks: {
        get: bind(db, askQuery.get),
        list: bind(db, askQuery.list),
        trees: bind(db, askQuery.trees),
        openPermission: bind(db, askQuery.openPermission),
        openPermissionsOfRun: bind(db, askQuery.openPermissionsOfRun),
        openStuckOfRun: bind(db, askQuery.openStuckOfRun),
        openOfRun: bind(db, askQuery.openOfRun),
      },
      captain: {
        history: bind(db, captainQuery.history),
        latestRun: () => captainQuery.latestRun(db),
        resumableRun: () => captainQuery.resumableRun(db),
        latestCheckpoint: () => captainQuery.latestCheckpoint(db),
      },
      sources: {
        list: () => sourceQuery.list(db),
        get: bind(db, sourceQuery.get),
        items: bind(db, sourceQuery.items),
        item: bind(db, sourceQuery.item),
        watches: bind(db, sourceQuery.watches),
        watch: bind(db, sourceQuery.watch),
      },
      cleanup: { pending: () => pendingJobs(db) },
      verdicts: { list: (taskRef: string) => verdicts.list(db, taskRef) },
      plans: { get: bind(db, planQuery.get) },
      comments: {
        list: bind(db, commentQuery.list),
        /** One thread by id, whatever became of its task; null when there is no such thread. */
        get: (id: string) => commentQuery.get(db, id),
        /** The task a thread is on (null for an unknown thread). */
        taskOfThread: (ref: string) => taskOfThread(db, resolveId(db, 'commentThread', ref)),
      },
      worktrees: {
        forTask: (taskId: string) => findWorktree(db, taskId),
        /** Every task under `ref` (itself included) that has had a worktree. */
        inSubtree: (ref: string) => worktreesOf(db, subtreeIds(db, resolveId(db, 'task', ref))),
        all: () => allWorktrees(db),
        commits: (taskId: string) => commitsOf(db, taskId),
      },
      events: {
        tail: bind(db, tail),
        read: bind(db, readEvents),
        lastSeq: () => lastSeq(db),
        /** Who created an entity (its `*.created` event's actor); null when unknown. */
        creatorOf: (entity: string, entityId: string): string | null => {
          const v: unknown = db
            .prepare(
              `SELECT actor FROM events WHERE entity = ? AND entity_id = ? AND type = ? ORDER BY seq LIMIT 1`,
            )
            .pluck()
            .get(entity, entityId, `${entity}.created`);
          return typeof v === 'string' ? v : null;
        },
        /** How many events of a type an actor has written (agent limits, §10.4). */
        countBy: (type: string, actor: string): number => {
          const v: unknown = db
            .prepare('SELECT count(*) FROM events WHERE type = ? AND actor = ?')
            .pluck()
            .get(type, actor);
          return typeof v === 'number' ? v : 0;
        },
        /**
         * Whether a task went from draft to approved: a plan was approved for it. A top-level task
         * created approved is a card the person runs; one approved as a plan runs on its own (§13).
         */
        approvedFromDraft: (taskId: string): boolean =>
          db
            .prepare(
              `SELECT 1 FROM events WHERE entity = 'task' AND entity_id = ? AND type = 'task.updated'
                 AND json_extract(payload, '$.before.phase') = 'draft'
                 AND json_extract(payload, '$.after.phase') = 'approved' LIMIT 1`,
            )
            .pluck()
            .get(taskId) !== undefined,
        /** Tasks an actor created since a time that started approved (Captain's limit, §10.4). */
        countApprovedCreatedSince: (actor: string, since: string): number => {
          const v: unknown = db
            .prepare(
              `SELECT count(*) FROM events WHERE type = 'task.created' AND actor = ? AND ts >= ?
                 AND json_extract(payload, '$.task.phase') = 'approved'`,
            )
            .pluck()
            .get(actor, since);
          return typeof v === 'number' ? v : 0;
        },
      },
    },
  };
}

export type Core = ReturnType<typeof createCore>;

const bind =
  <P, R>(db: Db, fn: (db: Db, p: P) => R) =>
  (p: P): R =>
    fn(db, p);
