import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { ConfidenceSchema, RoleSchema, RunStateSchema, VerdictResultSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema, VerdictIdSchema } from '../ids.ts';

/**
 * A run as clients see it (§5.3). Process details (pid, pgid, sid, pid_start, daemon_epoch) and
 * the run token stay inside the daemon: the token must never leave it, and pids are meaningless
 * to clients.
 */
export const RunSchema = z.object({
  id: RunIdSchema,
  /** null for the Captain run. */
  taskId: TaskIdSchema.nullable(),
  role: RoleSchema,
  adapter: z.string(),
  model: z.string(),
  effort: z.string().nullable(),
  cwd: z.string(),
  sessionRef: z.string().nullable(),
  resumedFrom: RunIdSchema.nullable(),
  state: RunStateSchema,
  confidence: ConfidenceSchema,
  takenOver: z.boolean(),
  lastSignal: z.string().nullable(),
  lastSignalAt: TimestampSchema.nullable(),
  tokensIn: z.int().nonnegative(),
  tokensOut: z.int().nonnegative(),
  /** Client-side estimate for interactive runs, exact for headless (§8.3). */
  costUsd: z.number().nonnegative().nullable(),
  costIsEstimate: z.boolean(),
  ctxTokens: z.int().nonnegative().nullable(),
  ctxWindow: z.int().positive().nullable(),
  /** As reported by the agent; may be relative to its auto-compact threshold. */
  ctxPct: z.number().min(0).max(100).nullable(),
  diffStat: z.string().nullable(),
  exitCode: z.int().nullable(),
  createdAt: TimestampSchema,
  startedAt: TimestampSchema.nullable(),
  endedAt: TimestampSchema.nullable(),
});
export type Run = z.infer<typeof RunSchema>;

export const VerdictSchema = z.object({
  id: VerdictIdSchema,
  runId: RunIdSchema,
  verifierRunId: RunIdSchema.nullable(),
  result: VerdictResultSchema,
  passed: z.int().nonnegative().nullable(),
  total: z.int().nonnegative().nullable(),
  evidenceRef: z.string().nullable(),
  createdAt: TimestampSchema,
});
export type Verdict = z.infer<typeof VerdictSchema>;
