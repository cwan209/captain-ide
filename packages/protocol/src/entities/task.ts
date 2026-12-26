import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import {
  DisplayStateSchema,
  SizeSchema,
  TaskIntentSchema,
  TaskPhaseSchema,
  TaskVerifySchema,
  VerdictResultSchema,
} from '../enums.ts';
import { RunIdSchema, TaskIdSchema } from '../ids.ts';

/**
 * How a task's size changed after its plan was approved (1.91.0): part of its work became a task of
 * its own (`split_into`), it is such a part (`split_from`), or it took over the work of another
 * (`merged`). What is to be built stayed the same.
 */
export const ReshapedSchema = z.object({
  how: z.enum(['split_into', 'split_from', 'merged']),
  /** The other task, and its title then. */
  taskId: TaskIdSchema,
  title: z.string(),
  why: z.string(),
  /** A worker was on this one already. */
  underWay: z.boolean(),
});
export type Reshaped = z.infer<typeof ReshapedSchema>;

/** A task definition (§5.2). Runs are separate (run.ts): one task, many runs. */
export const TaskSchema = z.object({
  id: TaskIdSchema,
  parentId: TaskIdSchema.nullable(),
  ord: z.number(),
  title: z.string().min(1).max(200),
  brief: z.string(),
  acceptance: z.string(),
  phase: TaskPhaseSchema,
  intent: TaskIntentSchema,
  archivedAt: TimestampSchema.nullable(),
  model: z.string().nullable(),
  effort: z.string().nullable(),
  size: SizeSchema.nullable(),
  leaderRunId: RunIdSchema.nullable(),
  pickedRunId: RunIdSchema.nullable(),
  /**
   * The repository a top-level task's tree works in (§15.1): a directory name under the workspace
   * or an absolute path. Null on subtasks (they use their tree's) and for the workspace itself.
   * Events written before 1.4.0 have none.
   */
  repo: z.string().min(1).nullable().default(null),
  /**
   * A plan option (#108): one of several alternative splits of its parent, offered for the person
   * to pick (`plan.pick`). Its children are that option's subtasks; it never runs itself. Rows and
   * events written before 1.10.0 have no such field, hence the default.
   */
  isOption: z.boolean().default(false),
  /**
   * The tree works in no repository (§15.2, 1.13.0): research, docs, ops. Its tasks run in one
   * plain directory Captain makes for the tree, with no worktree, branch, commit or PR. Top-level
   * only, like `repo`, and never both: always false on a subtask, which works where its top-level task
   * says. Events written before 1.13.0 have none.
   */
  noRepo: z.boolean().default(false),
  /**
   * Each direct subtask gets its own draft PR and the task itself opens none (1.41.0). A subtask's
   * PR is based on the default branch, or on the branch of the subtask it waits for. Top-level
   * only; absent (one PR for the whole tree) on subtasks and where nobody chose it.
   */
  prPerSubtask: z.boolean().optional(),
  /** What a verifier checks here (1.78.0); absent where nobody chose. */
  verify: TaskVerifySchema.optional(),
  /** Oldest first (1.91.0); absent where nothing was split or merged. */
  reshaped: z.array(ReshapedSchema).optional(),
  /** CAS version: every write increments it; writers must pass the version they read. */
  version: z.int().nonnegative(),
  createdAt: TimestampSchema,
  updatedAt: TimestampSchema,
});
export type Task = z.infer<typeof TaskSchema>;

/** "blocker blocks blocked". */
export const TaskDepSchema = z.object({
  blockerId: TaskIdSchema,
  blockedId: TaskIdSchema,
  /**
   * The work waits until the person merged the PR of the first task: true while it waits, false once
   * it is merged. Absent: done is enough.
   */
  untilMerged: z.boolean().optional(),
  /** Since 1.93: what the second needs of the first is on its branch, though the first goes on. */
  handedOn: z.boolean().optional(),
});
export type TaskDep = z.infer<typeof TaskDepSchema>;

/** Aggregates over a subtree, for home-page badges. */
export const TaskBadgesSchema = z.object({
  total: z.int().nonnegative(),
  done: z.int().nonnegative(),
  running: z.int().nonnegative(),
  failed: z.int().nonnegative(),
  asksForUser: z.int().nonnegative(),
  /**
   * Cost of every run on the task and below it (§8.3), in USD: workers, leaders and verifiers,
   * archived children included (money spent stays spent). Captain's runs belong to no task.
   */
  costUsd: z.number().nonnegative(),
  /** Part of costUsd is a client-side estimate (statusLine), not a billed figure. */
  costIsEstimate: z.boolean(),
  /** Cost of this task's own runs only, children left out. */
  ownCostUsd: z.number().nonnegative(),
});
export type TaskBadges = z.infer<typeof TaskBadgesSchema>;

/** The newest verdict on a task, as tree views show it: `PASS`, `PARTIAL 10/12`, `FAIL`. */
export const VerdictBriefSchema = z.object({
  stage: z.enum(['commands', 'verifier']),
  result: VerdictResultSchema,
  passed: z.int().nonnegative().nullable(),
  total: z.int().nonnegative().nullable(),
  createdAt: TimestampSchema,
});
export type VerdictBrief = z.infer<typeof VerdictBriefSchema>;

/** A task plus everything core derives about it. Derived fields are read-only. */
export const TaskNodeSchema = TaskSchema.extend({
  displayState: DisplayStateSchema,
  ready: z.boolean(),
  wave: z.int().nonnegative().nullable(),
  onCriticalPath: z.boolean(),
  currentRunId: RunIdSchema.nullable(),
  childCount: z.int().nonnegative(),
  badges: TaskBadgesSchema,
  /** The task's newest verdict (§5.3); null when it was never verified. Since 1.5.0. */
  verdict: VerdictBriefSchema.nullable(),
  /**
   * `task.tree` with `maxText` shortened brief or acceptance (1.43.0): only their start is here.
   * `task.get` has all of it. Never save such a text back.
   */
  textCut: z.literal(true).optional(),
});
export type TaskNode = z.infer<typeof TaskNodeSchema>;

/** Fields a caller may change with task.update. Structure (parent, order, deps) has its own methods. */
export const TaskPatchSchema = z
  .object({
    title: TaskSchema.shape.title,
    brief: z.string(),
    acceptance: z.string(),
    intent: TaskIntentSchema,
    model: z.string().nullable(),
    effort: z.string().nullable(),
    size: SizeSchema.nullable(),
    /** Top-level tasks only, and only before any of its tree has a worktree. Clears noRepo. */
    repo: z.string().min(1).nullable(),
    /** Top-level tasks only (§15.2): true clears repo; not once the tree has a worktree. */
    noRepo: z.boolean(),
    /** Top-level tasks only (1.41.0), and only before any subtask has a branch. */
    prPerSubtask: z.boolean(),
    /** 1.78.0. In an approved tree an agent may only ask for more checks, never for fewer. */
    verify: TaskVerifySchema,
  })
  .partial()
  .refine((p) => Object.keys(p).length > 0, 'patch is empty');
export type TaskPatch = z.infer<typeof TaskPatchSchema>;
