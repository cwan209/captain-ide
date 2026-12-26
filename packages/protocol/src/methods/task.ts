import { z } from 'zod';
import { ActorSchema, PageParamsSchema, TimestampSchema, pageOf } from '../common.ts';
import { EventTypeSchema } from '../events.ts';
import { TaskReportSchema } from '../entities/report.ts';
import { ImprovementsSchema } from '../entities/improve.ts';
import { TaskResultSchema } from '../entities/result.ts';
import { FailedPrSchema, TaskPrSchema } from '../entities/source.ts';
import { TaskDepSchema, TaskNodeSchema, TaskPatchSchema, TaskSchema } from '../entities/task.ts';
import { SizeSchema, TaskPhaseSchema, TaskVerifySchema } from '../enums.ts';
import { IdRefSchema, RunIdSchema, TaskIdSchema } from '../ids.ts';
import { READ_ANY, USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';
import { VerifyStartedSchema } from './verdict.ts';

const ExpectVersion = z.int().nonnegative();

/**
 * The task's changes are already merged into its parent's branch, so they ship with the parent
 * although the task is cancelled or deleted (1.46.0). `undo` is the command that takes them out.
 */
const StillShipsSchema = z.object({
  taskId: z.string(),
  title: z.string(),
  branch: z.string(),
  undo: z.string(),
});

export const taskMethods = defineMethods('task', {
  create: method({
    summary: 'Create a task. Under a parent, a worker creates draft children only.',
    params: z.object({
      title: z.string().min(1).max(200),
      parentId: IdRefSchema.optional(),
      brief: z.string().optional(),
      acceptance: z.string().optional(),
      model: z.string().optional(),
      effort: z.string().optional(),
      size: SizeSchema.optional(),
      /**
       * Default: the parent's phase; top-level tasks start approved (a card you can run). Planning
       * creates draft nodes that plan approval materializes (§5.2).
       */
      phase: TaskPhaseSchema.optional(),
      /** Insert before this sibling; default is last. */
      before: IdRefSchema.optional(),
      /**
       * Top-level only: the repository its tree works in, a directory under the workspace or an
       * absolute path (a bare repository works too). Default: the workspace itself.
       */
      repo: z.string().min(1).optional(),
      /**
       * A plan option (#108): one alternative split of a draft parent, its subtasks as children.
       * Always a draft; the person keeps one with `plan.pick`.
       */
      option: z.boolean().optional(),
      /**
       * Top-level only (§15.2, 1.13.0): the work is not code in a repository (research, docs, ops).
       * Its tree runs in a plain directory, without worktrees, branches, commits or PRs.
       */
      noRepo: z.boolean().optional(),
      /** Top-level only (1.41.0): each direct subtask gets its own draft PR, the task itself none. */
      prPerSubtask: z.boolean().optional(),
      /** What a verifier checks here (1.78.0). */
      verify: TaskVerifySchema.optional(),
    }),
    result: z.object({ task: TaskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task', external: 'token' },
    cli: {
      path: ['task', 'new'],
      positional: ['title'],
      fileArgs: ['brief', 'acceptance'],
      aliases: { parent: 'parentId' },
      examples: [
        'capi task new "Add login page" --parent t_7f3a --model sonnet --brief-file brief.md',
        'capi task new "Option A: by layer" --parent t_7f3a --option --brief "fewer merges, less parallel"',
        'capi task new "Compare three CI providers" --no-repo --phase draft',
      ],
    },
  }),

  get: method({
    summary: 'One task with its dependencies.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({
      task: TaskNodeSchema,
      blockers: z.array(TaskIdSchema),
      blocks: z.array(TaskIdSchema),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task get t_9c1d --json'] },
  }),

  tree: method({
    summary: 'A subtree (or all top-level tasks) with derived state and badges, as a flat list.',
    params: z.object({
      rootId: IdRefSchema.optional(),
      depth: z.int().min(0).max(32).optional(),
      includeArchived: z.boolean().optional(),
      /**
       * Give at most this many characters of each brief and acceptance (1.43.0); nodes that lost
       * some have `textCut`. For a list of many tasks, whose full texts may not fit in one reply.
       */
      maxText: z.int().nonnegative().optional(),
    }),
    result: z.object({ nodes: z.array(TaskNodeSchema), deps: z.array(TaskDepSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      positional: ['rootId'],
      examples: ['capi task tree', 'capi task tree t_7f3a --depth 2 --json'],
    },
  }),

  openPr: method({
    summary:
      "Push a top-level task's branch and open a draft PR from it, or push new commits to the PR it already has. Runs in the daemon with the person's git and gh logins, so an agent needs neither in its sandbox. A worker may do this for its own task only.",
    params: z.object({
      id: IdRefSchema,
      /** Default: the task's title. */
      title: z.string().min(1).max(256).optional(),
      /** Markdown. Default: the task's brief and acceptance criteria. */
      body: z.string().max(60_000).optional(),
    }),
    result: z.object({
      url: z.string(),
      /** false: the branch already had an open PR, which now has the new commits. */
      created: z.boolean(),
      branch: z.string(),
      base: z.string(),
    }),
    mutates: true,
    perm: { user: 'any', worker: 'own_task' },
    cli: {
      path: ['task', 'pr'],
      positional: ['id'],
      fileArgs: ['body'],
      examples: [
        'capi task pr t_9c1d --title "Add login page" --body-file /tmp/pr.md',
        'capi task pr t_9c1d',
      ],
    },
  }),

  /** 1.92. */
  pushToPr: method({
    summary:
      "Push a task's commits to the branch of an open PR that no Quoll task made, for a task that is to change that PR. Never forced: the task's branch must hold everything the PR has. Refused unless the person's own words name the PR, for a PR from a fork, and when somebody pushed there meanwhile.",
    params: z.object({
      id: IdRefSchema,
      /** The PR's full URL. */
      url: z.string().min(1).max(500),
    }),
    result: z.object({
      url: z.string(),
      /** The PR's branch, and the commit it is at now. */
      branch: z.string(),
      headSha: z.string(),
      /** false: it had all of the task's commits already. */
      pushed: z.boolean(),
    }),
    mutates: true,
    perm: { user: 'any', leader: 'subtree', worker: 'own_task' },
    cli: {
      path: ['task', 'push-to-pr'],
      positional: ['id', 'url'],
      examples: ['capi task push-to-pr t_9c1d https://github.com/acme/app/pull/6'],
    },
  }),

  /** 1.93. */
  handOn: method({
    summary:
      'Let tasks that wait for this one start before it is done: merges what it has committed into the branch they start from. A worker may do this for its own task only.',
    params: z.object({
      id: IdRefSchema,
      to: z
        .array(IdRefSchema)
        .min(1)
        .max(50)
        .optional()
        .describe('The tasks that can start now; default: all that wait for this one'),
    }),
    /** `to`: those that no longer wait for this task. */
    result: z.object({ commit: z.string(), to: z.array(TaskIdSchema) }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task' },
    cli: {
      path: ['task', 'hand-on'],
      positional: ['id'],
      examples: [
        'capi task hand-on t_1111 --to t_2222   # t_2222 starts on what t_1111 has committed',
        'capi task hand-on t_1111',
      ],
    },
  }),

  prs: method({
    summary:
      'The PRs of a task and those under it, newest first: state as of the last poll, and what Quoll is doing about each. Titles are untrusted text from GitHub.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ items: z.array(TaskPrSchema), failed: z.array(FailedPrSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task prs t_9c1d --json'] },
  }),

  /** Since 1.57.0. */
  mergePr: method({
    summary:
      "Merge an open PR of the task, or of one under it, on GitHub with the person's gh login. The person only: no agent may merge. Uses the way of merging gh would offer first in that repository.",
    params: z.object({
      id: IdRefSchema,
      url: z.string().min(1),
      /** The commit the person saw. A PR that has moved on since is not merged. */
      headSha: z.string().min(1).optional(),
    }),
    result: z.object({
      /** false: GitHub merges it later, by its merge queue. */
      merged: z.boolean(),
      how: z.enum(['merge', 'squash', 'rebase']),
    }),
    mutates: true,
    destructive: true,
    perm: USER_ONLY,
    cli: {
      path: ['task', 'merge-pr'],
      positional: ['id', 'url'],
      examples: ['capi task merge-pr t_9c1d https://github.com/acme/app/pull/12 --yes'],
    },
  }),

  /** Since 1.57.0. */
  readyPr: method({
    summary:
      "Mark a draft PR of the task, or of one under it, as ready for review, with the person's gh login. GitHub then asks its reviewers.",
    params: z.object({ id: IdRefSchema, url: z.string().min(1) }),
    result: z.object({ url: z.string() }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      path: ['task', 'ready-pr'],
      positional: ['id', 'url'],
      examples: ['capi task ready-pr t_9c1d https://github.com/acme/app/pull/12'],
    },
  }),

  update: method({
    summary: 'Change task fields. Requires the version you read (CAS); conflict exits 4.',
    params: z.object({ id: IdRefSchema, expectVersion: ExpectVersion, patch: TaskPatchSchema }),
    result: z.object({
      task: TaskSchema,
      /** Only when the patch cancels the task. Since 1.46.0. */
      stillShips: StillShipsSchema.optional(),
    }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task', external: 'token' },
    cli: {
      path: ['task', 'set'],
      positional: ['id'],
      examples: ['capi task set t_9c1d --intent verify --expect-version 7'],
    },
  }),

  move: method({
    summary: 'Re-parent or reorder a task. The daemon computes ord.',
    params: z.object({
      id: IdRefSchema,
      expectVersion: ExpectVersion,
      newParentId: IdRefSchema.nullable(),
      before: IdRefSchema.optional(),
    }),
    result: z.object({ task: TaskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      positional: ['id', 'newParentId'],
      examples: ['capi task move t_9c1d t_7f3a --expect-version 3'],
    },
  }),

  addDep: method({
    summary: 'Record that one task blocks another. Rejects cycles.',
    params: z.object({
      blockerId: IdRefSchema,
      blockedId: IdRefSchema,
      untilMerged: z
        .boolean()
        .optional()
        .describe(
          'Wait until the PR of the first task is merged, not only until it is done; the approved task then starts by itself',
        ),
    }),
    result: z.object({ dep: TaskDepSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      path: ['task', 'block'],
      positional: ['blockerId', 'blockedId'],
      examples: [
        'capi task block t_1111 t_2222   # t_1111 blocks t_2222',
        'capi task block t_1111 t_2222 --until-merged   # t_2222 starts once the PR of t_1111 is merged',
      ],
    },
  }),

  removeDep: method({
    summary: 'Remove a dependency.',
    params: z.object({ blockerId: IdRefSchema, blockedId: IdRefSchema }),
    result: z.object({ removed: z.boolean() }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      path: ['task', 'unblock'],
      positional: ['blockerId', 'blockedId'],
      examples: ['capi task unblock t_1111 t_2222'],
    },
  }),

  log: method({
    summary: 'Append a progress note or a piece of evidence to a task.',
    params: z.object({
      id: IdRefSchema,
      kind: z.enum(['note', 'evidence']),
      text: z.string().min(1),
    }),
    result: z.object({ seq: z.int().positive() }),
    mutates: true,
    perm: {
      user: 'any',
      captain: 'any',
      leader: 'subtree',
      worker: 'own_task',
      verifier: 'own_task',
      external: 'token',
    },
    cli: {
      positional: ['id'],
      fileArgs: ['text'],
      examples: ['capi task log t_9c1d --kind evidence --text "all 42 tests pass"'],
    },
  }),

  brief: method({
    summary:
      'The brief an agent starts from: the task, its acceptance, where it sits in the tree, what it waits on.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ brief: z.string() }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task brief t_9c1d'] },
  }),

  verify: method({
    summary:
      "Check a task's work: run the workspace's verify.commands in its worktree, then a verifier agent against its acceptance.",
    params: z.object({
      id: IdRefSchema,
      /** Verifier model; default the daemon's verifier model (haiku). */
      model: z.string().optional(),
      /**
       * Cross-verify (§21.1): one verifier per model, in place of `model`. If their results differ
       * nobody decides automatically: the task stays in verify and an ask says who judged what.
       * `--verifiers haiku,sonnet` and repeated flags both work.
       */
      verifiers: z.array(z.string().min(1)).max(8).optional(),
    }),
    result: VerifyStartedSchema,
    mutates: true,
    // §10.4: judging acceptance is the person's (or the verifier's own record); agents ask for it.
    perm: { user: 'any' },
    cli: {
      positional: ['id'],
      examples: ['capi task verify t_9c1d', 'capi task verify t_9c1d --verifiers haiku,sonnet'],
    },
  }),

  commits: method({
    summary:
      "A task's branch and the commits found on it (§19.3); a merged subtask also has its merge commit on the parent's branch.",
    params: z.object({ id: IdRefSchema }),
    result: z.object({
      /** null until the task has had a worktree. */
      branch: z.string().nullable(),
      baseSha: z.string().nullable(),
      /** The merge commit on the parent's branch, once this subtask is merged into it. */
      mergedSha: z.string().nullable(),
      items: z.array(
        z.object({ sha: z.string(), runId: RunIdSchema.nullable(), createdAt: TimestampSchema }),
      ),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task commits t_9c1d --json'] },
  }),

  history: method({
    summary: 'Notes, evidence and changes of one task, newest last.',
    params: PageParamsSchema.extend({ id: IdRefSchema }),
    result: pageOf(
      z.object({
        seq: z.int().positive(),
        ts: TimestampSchema,
        actor: ActorSchema,
        type: EventTypeSchema,
        /** One line for people and agents; the full payload is in `capi events tail`. */
        text: z.string(),
      }),
    ),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task history t_9c1d --limit 20'] },
  }),

  report: method({
    summary:
      "Where a task's time and tokens went, its whole subtree included: a timeline per run of model turns, tool calls (scripts, file edits), waits for a person and Quoll's own steps, totals per task, and hints on what to make faster or cheaper.",
    params: z.object({
      id: IdRefSchema,
      /** Past this many segments a run's shortest neighbours of one kind are merged. */
      maxSegmentsPerRun: z.int().min(10).max(5000).optional(),
      /** Language of the hints' prose (1.38.0); Chinese when absent. */
      lang: z.enum(['zh', 'en']).optional(),
    }),
    result: TaskReportSchema,
    mutates: false,
    perm: READ_ANY,
    cli: {
      positional: ['id'],
      examples: ['capi task report t_9c1d', 'capi task report t_9c1d --json'],
    },
  }),

  /** Since 1.76.0. Asks a model once, unless `saved`. */
  improve: method({
    summary:
      'What could go better, from the tasks of the same repository: at most three points, each with what was counted and what to change. First what saves you being called back, then time, then tokens. Takes up to two minutes; --saved shows the last answer.',
    params: z.object({
      /** Any task of the repository. */
      id: IdRefSchema,
      lang: z.enum(['zh', 'en']).optional(),
      /** Only the answer kept from last time, null when there is none. */
      saved: z.boolean().optional(),
    }),
    result: z.object({ improvements: ImprovementsSchema.nullable() }),
    mutates: false,
    perm: { user: 'any', captain: 'any' },
    cli: {
      positional: ['id'],
      examples: ['capi task improve t_9c1d', 'capi task improve t_9c1d --saved'],
    },
  }),

  result: method({
    summary:
      "What a task's agents said when they finished: the closing reply of its own agent, and a shortened one for each direct subtask.",
    params: z.object({ id: IdRefSchema }),
    result: TaskResultSchema,
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi task result t_9c1d'] },
  }),

  archive: method({
    summary: 'Archive a subtree (reversible). Removes worktrees, keeps logs and branches.',
    params: z.object({
      id: IdRefSchema,
      stopRuns: z.boolean().optional(),
      force: z.boolean().optional(),
    }),
    result: z.object({ archived: z.int().nonnegative(), worktreesRemoved: z.int().nonnegative() }),
    mutates: true,
    perm: { user: 'any', captain: 'any' },
    cli: { positional: ['id'], examples: ['capi task archive t_7f3a --stop-runs'] },
  }),

  unarchive: method({
    summary: 'Restore an archived subtree.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ restored: z.int().nonnegative() }),
    mutates: true,
    perm: { user: 'any', captain: 'any' },
    cli: { positional: ['id'], examples: ['capi task unarchive t_7f3a'] },
  }),

  /** Since 1.91.0. */
  split: method({
    summary:
      'Make a new task of some acceptance criteria of a subtask that is not finished. They move as they stand; what waits for the subtask waits for both. Requires the version you read: the criteria that stay get new numbers.',
    params: z.object({
      id: IdRefSchema,
      expectVersion: ExpectVersion,
      title: z.string().min(1).max(200),
      /** The numbers of the criteria that move; at least one stays. */
      criteria: z.array(z.int().positive()).min(1).max(100),
      /** What the new task is for and how to do it. */
      brief: z.string().min(1),
      /** The brief of the subtask it comes from, without what moved; default: it stays, with a note. */
      left: z.string().min(1).optional(),
      /** One sentence for the person, in the plan's language. */
      why: z.string().min(1).max(300),
      /** The new task waits for the one it comes from. Without it they run side by side. */
      after: z.boolean().optional(),
      /** Of the new task; default: that of the one it comes from. */
      model: z.string().optional(),
      effort: z.string().optional(),
      size: SizeSchema.optional(),
    }),
    result: z.object({ task: TaskSchema, from: TaskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      positional: ['id', 'title'],
      fileArgs: ['brief', 'left'],
      examples: [
        'capi task split t_9c1d "Export as PDF" --criteria 3 --criteria 4 --expect-version 2 --size M --brief-file /tmp/new.md --left-file /tmp/left.md --why "The export alone is a quarter of an hour"',
      ],
    },
  }),

  /** Since 1.91.0. */
  merge: method({
    summary:
      'Put a subtask nobody worked on yet into the one beside it: its brief, acceptance criteria and waits go there, and it leaves the tree.',
    params: z.object({
      id: IdRefSchema,
      into: IdRefSchema,
      /** One sentence for the person, in the plan's language. */
      why: z.string().min(1).max(300),
      /** What the two together are called; default: the title of `into`. */
      title: z.string().min(1).max(200).optional(),
      size: SizeSchema.optional(),
    }),
    result: z.object({ task: TaskSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      positional: ['id', 'into'],
      examples: [
        'capi task merge t_9c1d t_7f3a --size M --why "Both change the same form, and each is a few minutes"',
      ],
    },
  }),

  delete: method({
    summary: 'Permanently delete a subtree, its runs, logs and events (§5.9). Use --dry-run first.',
    params: z.object({
      id: IdRefSchema,
      deleteBranches: z.boolean().optional(),
      force: z.boolean().optional(),
      /** Also the lessons the person kept from it; those not kept yet always go. Since 1.56. */
      dropLessons: z.boolean().optional(),
    }),
    result: z.object({
      tasks: z.int().nonnegative(),
      runs: z.int().nonnegative(),
      bytesFreed: z.int().nonnegative(),
      dirtyWorktrees: z.array(z.string()),
      unmergedBranches: z.array(z.string()),
      openPrs: z.array(z.string()),
      /** The repository the tree works in; null when it has none (see `dir`) or none resolves. Since 1.17.0. */
      repo: z.string().nullable().optional(),
      /** The plain directory of a tree without a repository (§15.2), else null. Since 1.17.0. */
      dir: z.string().nullable().optional(),
      stillShips: StillShipsSchema.nullable().optional(),
      /** Lessons the person kept from it, which stay unless `dropLessons`. Since 1.56. */
      lessons: z.int().nonnegative().optional(),
    }),
    mutates: true,
    destructive: true,
    perm: { user: 'any' },
    cli: {
      positional: ['id'],
      examples: ['capi task delete t_7f3a --dry-run', 'capi task delete t_7f3a --yes'],
    },
  }),
});
