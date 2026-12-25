import { z } from 'zod';
import { TaskIdSchema } from '../ids.ts';
import { TimestampSchema } from '../common.ts';

/** `task.improve` (1.76.0): what could go better across the tasks of one repository. */
export const ImprovementSchema = z.object({
  /** What it saves first: the person's attention, else time, else tokens. */
  saves: z.enum(['attention', 'time', 'tokens']),
  title: z.string(),
  /** What happens now, and what to change. One or two sentences each. */
  problem: z.string(),
  change: z.string(),
  /** A few words for each step, now and after the change: for a drawing. */
  before: z.array(z.string()),
  after: z.array(z.string()),
  /** What was counted, over all the tasks looked at. */
  now: z.object({
    calledBack: z.int().nonnegative(),
    ms: z.int().nonnegative(),
    usd: z.number().nonnegative(),
  }),
  /** The part of `now` that the change could save, 0 to 1: the model's estimate. */
  share: z.number().min(0).max(1),
  /** What it was read from, in the words of the records. */
  evidence: z.array(z.object({ text: z.string(), taskId: TaskIdSchema.nullable() })),
});
export type Improvement = z.infer<typeof ImprovementSchema>;

export const ImprovementsSchema = z.object({
  generatedAt: TimestampSchema,
  /** The top-level tasks looked at, newest first. */
  tasks: z.array(z.object({ id: TaskIdSchema, title: z.string() })),
  /**
   * How often the person was called back to a task after they had approved its plan, and how often
   * of it for something that closed before they did anything.
   */
  calledBack: z.object({
    times: z.int().nonnegative(),
    closedByThemselves: z.int().nonnegative(),
  }),
  /** At most three; what saves most attention first, then time, then tokens. */
  points: z.array(ImprovementSchema),
  /** What the judging cost. */
  costUsd: z.number().nonnegative(),
});
export type Improvements = z.infer<typeof ImprovementsSchema>;
