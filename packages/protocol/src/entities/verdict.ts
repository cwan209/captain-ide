import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { VerdictResultSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema, VerdictIdSchema } from '../ids.ts';

/**
 * One verification of a task's work (§5.3, §12). `stage` says who judged: the workspace's
 * `verify.commands` (lint, types, tests), which must pass before a verifier agent looks, or the
 * verifier agent against the acceptance criteria.
 */
export const VerdictSchema = z.object({
  id: VerdictIdSchema,
  taskId: TaskIdSchema,
  /** The worker run whose work was checked; null when the task had none. */
  runId: RunIdSchema.nullable(),
  /** The verifier run; null for the commands stage. */
  verifierRunId: RunIdSchema.nullable(),
  stage: z.enum(['commands', 'verifier']),
  result: VerdictResultSchema,
  /** Acceptance criteria met, of how many (verifier stage). */
  passed: z.int().nonnegative().nullable(),
  total: z.int().nonnegative().nullable(),
  /** What was checked and what failed: shown in Needs you and sent to the worker. */
  summary: z.string(),
  createdAt: TimestampSchema,
});
export type Verdict = z.infer<typeof VerdictSchema>;
