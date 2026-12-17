import { z } from 'zod';
import { AskSchema } from '../entities/ask.ts';
import { CommentFieldSchema } from '../entities/comment.ts';
import { PlanSchema } from '../entities/plan.ts';
import { TaskSchema } from '../entities/task.ts';
import { IdRefSchema, TaskIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** One reason a plan cannot be approved, attached to `validation` errors as `data.problems`. */
export const PlanProblemSchema = z.object({
  taskId: TaskIdSchema,
  problem: z.enum(['no_brief', 'no_acceptance', 'deadlock', 'parent_is_draft', 'unpicked_options']),
  message: z.string(),
});
export type PlanProblem = z.infer<typeof PlanProblemSchema>;

/**
 * Where a task field's text sits in a generated PLAN.md: it starts at (line, col), both 0-based,
 * and is copied verbatim from there, so a selection in the document maps back to (task, field,
 * offset) for comments.
 */
export const PlanSectionSchema = z.object({
  taskId: TaskIdSchema,
  field: CommentFieldSchema.exclude(['node']),
  line: z.int().nonnegative(),
  col: z.int().nonnegative(),
});
export type PlanSection = z.infer<typeof PlanSectionSchema>;

export const planMethods = defineMethods('plan', {
  get: method({
    summary:
      "A task's plan: its prose and PLAN.md generated from the prose and the tree below it (never hand-edited).",
    params: z.object({ id: IdRefSchema }),
    result: z.object({
      /** Null until someone writes prose for this task. */
      plan: PlanSchema.nullable(),
      /** Prose, then the task tree: titles, briefs, acceptance, size, model, effort, batch, deps. */
      markdown: z.string(),
      sections: z.array(PlanSectionSchema),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      path: ['plan', 'show'],
      positional: ['id'],
      examples: ['capi plan show t_7f3a', 'capi plan show t_7f3a --json'],
    },
  }),
  setProse: method({
    summary:
      'Write the prose half of a plan (goal, approach, trade-offs, risks). The task half is the tree: change tasks, not this.',
    params: z.object({
      id: IdRefSchema,
      prose: z.string().max(100_000),
      /** The plan's version (CAS); 0 when the task has no prose yet. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({ plan: PlanSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      path: ['plan', 'prose'],
      positional: ['id'],
      fileArgs: ['prose'],
      examples: ['capi plan prose t_7f3a --prose-file plan.md --expect-version 0'],
    },
  }),
  approve: method({
    summary:
      'Approve a plan: check the draft subtree (briefs, acceptance, no deadlock) and turn it into runnable tasks in one step.',
    params: z.object({
      /** The task whose draft subtree (itself included) is approved. */
      id: IdRefSchema,
      /** The root task's version (CAS): approving what you have not read is refused. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({ approved: z.array(TaskIdSchema), task: TaskSchema }),
    mutates: true,
    // A leader approves drafts below its task; its own top-level plan is the user's (handler).
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      examples: ['capi plan approve t_7f3a --expect-version 4'],
    },
  }),
  submit: method({
    summary:
      "Say a draft plan is ready: file its review in the user's Needs you. Call it after building or revising the tree, not before.",
    params: z.object({
      /** The top-level task whose draft tree is ready. */
      id: IdRefSchema,
      /** What the reviewer should know: what changed since they sent it back, open questions. */
      note: z.string().max(2000).optional(),
    }),
    /** The open review: a new one, or the one already open (submitting twice files one). */
    result: z.object({ ask: AskSchema }),
    mutates: true,
    // Plans for the user to review come from Captain (or the user marking their own); a leader's drafts are its own to approve.
    perm: { user: 'any', captain: 'any' },
    cli: {
      positional: ['id'],
      fileArgs: ['note'],
      examples: ['capi plan submit t_7f3a --note "split the API into two steps as you asked"'],
    },
  }),
  pick: method({
    summary:
      'Pick one plan option: its subtasks move up under the planned task, the other options are archived (still readable).',
    params: z.object({
      /** The option to keep (a task created with `option`). */
      id: IdRefSchema,
      /** The option's version (CAS): picking what you have not read is refused. */
      expectVersion: z.int().nonnegative(),
    }),
    result: z.object({
      /** The planned task, the options' parent. */
      parentId: TaskIdSchema,
      /** The picked option's subtasks, now children of the planned task. */
      kept: z.array(TaskIdSchema),
      /** The options not picked; archived with their subtrees, as is the emptied picked option. */
      dropped: z.array(TaskIdSchema),
    }),
    mutates: true,
    // Picking is the person's call (or Captain's on their behalf); a leader picks only below its task.
    perm: { user: 'any', captain: 'any', leader: 'subtree' },
    cli: {
      positional: ['id'],
      examples: ['capi plan pick t_8b2e --expect-version 0'],
    },
  }),
});
