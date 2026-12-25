import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { LessonIdSchema, TaskIdSchema } from '../ids.ts';

/**
 * `rule`: the person asked for it and it holds beyond that task. `pitfall`: went wrong and would
 * again. `fact`: about the repository, and written nowhere in it. `script`, since 1.81: a step that
 * agents repeat and a script could do; no agent gets it, the person makes a task of it.
 */
export const LessonKindSchema = z.enum(['rule', 'pitfall', 'fact', 'script']);
export type LessonKind = z.infer<typeof LessonKindSchema>;

/** Only a kept one reaches later tasks; a proposed one, from before 12/24, waits for the person. `removed`, since
 * 1.70: the weekly tidy-up took it out, and the person can bring it back. A dropped lesson is gone,
 * so it has no state. */
export const LessonStateSchema = z.enum(['proposed', 'kept', 'removed']);
export type LessonState = z.infer<typeof LessonStateSchema>;

/** What a finished task taught, for later tasks in the same repository. Since 1.56. */
export const LessonSchema = z.object({
  id: LessonIdSchema,
  /** The directory of the repository its task worked in. */
  repo: z.string(),
  kind: LessonKindSchema,
  title: z.string(),
  body: z.string(),
  /** The words of the record it was made from. */
  evidence: z.string(),
  state: LessonStateSchema,
  /** The top-level task it came from; the title stays when that task is deleted. */
  taskId: TaskIdSchema,
  taskTitle: z.string(),
  createdAt: TimestampSchema,
  updatedAt: TimestampSchema,
  /** The person kept, reworded or brought it back: the tidy-up leaves it alone. Since 1.70. */
  byPerson: z.literal(true).optional(),
  /** Why the tidy-up removed it. Since 1.70. */
  removedWhy: z.string().optional(),
});
export type Lesson = z.infer<typeof LessonSchema>;
