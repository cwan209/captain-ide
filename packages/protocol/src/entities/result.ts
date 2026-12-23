import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { RoleSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema } from '../ids.ts';

/** The words an agent ended its last turn with. Untrusted agent output (§10.5). */
export const TaskReplySchema = z.object({
  taskId: TaskIdSchema,
  runId: RunIdSchema,
  role: RoleSchema,
  model: z.string(),
  /** Markdown, as the agent wrote it. */
  text: z.string(),
  /** Only the start of it is here. */
  textCut: z.literal(true).optional(),
  at: TimestampSchema,
});
export type TaskReply = z.infer<typeof TaskReplySchema>;

export const TaskResultSchema = z.object({
  /** `null`: its agent has not finished a turn, or its session log is gone. */
  reply: TaskReplySchema.nullable(),
  /** The direct subtasks that have one, in the tree's order. */
  subtasks: z.array(TaskReplySchema),
});
export type TaskResult = z.infer<typeof TaskResultSchema>;
