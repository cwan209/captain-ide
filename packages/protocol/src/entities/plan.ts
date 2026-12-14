import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { TaskIdSchema } from '../ids.ts';

/** The prose half of a top-level task's plan (§5.2). The tree half is the tasks themselves. */
export const PlanSchema = z.object({
  rootTaskId: TaskIdSchema,
  prose: z.string(),
  version: z.int().positive(),
  approvedAt: TimestampSchema.nullable(),
  approvedBy: ActorSchema.nullable(),
});
export type Plan = z.infer<typeof PlanSchema>;
