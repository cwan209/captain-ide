import { z } from 'zod';
import { TaskSchema } from '../entities/task.ts';
import { IdRefSchema, TaskIdSchema } from '../ids.ts';
import { defineMethods, method } from './define.ts';

/** One reason a plan cannot be approved, attached to `validation` errors as `data.problems`. */
export const PlanProblemSchema = z.object({
  taskId: TaskIdSchema,
  problem: z.enum(['no_brief', 'no_acceptance', 'deadlock', 'parent_is_draft']),
  message: z.string(),
});
export type PlanProblem = z.infer<typeof PlanProblemSchema>;

export const planMethods = defineMethods('plan', {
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
});
