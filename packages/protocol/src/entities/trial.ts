import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { VerdictResultSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema, TrialIdSchema } from '../ids.ts';

/** A trial's life (§21.2): variants run, then all ended, or stopped early, or one was picked. */
export const TrialStateSchema = z.enum(['running', 'done', 'stopped', 'picked']);
export type TrialState = z.infer<typeof TrialStateSchema>;

/** How one variant ended (§21.3). `asked`: it is waiting on an ask. */
export const TrialOutcomeSchema = z.enum([
  'running',
  'finished',
  'failed',
  'over_budget',
  'stopped',
  'asked',
]);
export type TrialOutcome = z.infer<typeof TrialOutcomeSchema>;

/**
 * `model` or `model:effort`, as typed after `--variants`. Like `task.verify --verifiers`, one item
 * may hold several, comma-separated (`opus:high,sonnet:medium`); the daemon splits them.
 */
export const TrialVariantSpecSchema = z
  .string()
  .regex(
    /^[A-Za-z0-9._-]+(:[A-Za-z0-9._-]+)?(,[A-Za-z0-9._-]+(:[A-Za-z0-9._-]+)?)*$/,
    'expected model or model:effort, comma-separated',
  );

export const TrialVariantSchema = z.object({
  /** 1-based, as in the branch name `captain/<task>/try-<variant>`. */
  variant: z.int().positive(),
  model: z.string(),
  effort: z.string().nullable(),
});
export type TrialVariant = z.infer<typeof TrialVariantSchema>;

export const TrialSchema = z.object({
  id: TrialIdSchema,
  taskId: TaskIdSchema,
  briefHash: z.string(),
  baseSha: z.string(),
  variants: z.array(TrialVariantSchema),
  budgetUsd: z.number().positive(),
  verifierModel: z.string(),
  state: TrialStateSchema,
  pickedVariant: z.int().positive().nullable(),
  pickReason: z.string().nullable(),
  createdBy: z.string(),
  createdAt: TimestampSchema,
  endedAt: TimestampSchema.nullable(),
});
export type Trial = z.infer<typeof TrialSchema>;

/** One variant side by side with the others (§21.3): what `capi trial show --json` compares. */
export const TrialVariantViewSchema = TrialVariantSchema.extend({
  run: RunIdSchema.nullable(),
  branch: z.string().nullable(),
  outcome: TrialOutcomeSchema,
  verify: z
    .object({
      commands: z.enum(['pass', 'fail', 'none']),
      verdict: VerdictResultSchema.nullable(),
      passed: z.int().nonnegative().nullable(),
      total: z.int().nonnegative().nullable(),
      /** The verdict's reason, e.g. a variant failed for changing nothing (1.32.0). */
      summary: z.string().nullable().optional(),
    })
    .nullable(),
  costUsd: z.number().nonnegative().nullable(),
  /** The variant's share of the budget, its `--max-budget-usd` (1.23.0). */
  capUsd: z.number().nonnegative().optional(),
  /** Spent past its cap: Claude checks the cap only when a turn ends (1.23.0, §21.4). */
  overCap: z.boolean().optional(),
  durationSec: z.number().nonnegative().nullable(),
  turns: z.int().nonnegative().nullable(),
  asks: z.int().nonnegative(),
  diff: z
    .object({
      files: z.int().nonnegative(),
      insertions: z.int().nonnegative(),
      deletions: z.int().nonnegative(),
    })
    .nullable(),
});
export type TrialVariantView = z.infer<typeof TrialVariantViewSchema>;

export const TrialViewSchema = z.object({
  trial: TrialIdSchema,
  task: TaskIdSchema,
  state: TrialStateSchema,
  budgetUsd: z.number().positive(),
  spentUsd: z.number().nonnegative(),
  verifier: z.string(),
  pickedVariant: z.int().positive().nullable(),
  pickReason: z.string().nullable(),
  variants: z.array(TrialVariantViewSchema),
  /**
   * The task's own work, shown as #0 beside the variants (1.32.0): the variants redo the task from
   * where it began, and this is what it shipped. null when the task has no work of its own.
   */
  baseline: z
    .object({
      branch: z.string(),
      sha: z.string(),
      diff: z.object({
        files: z.int().nonnegative(),
        insertions: z.int().nonnegative(),
        deletions: z.int().nonnegative(),
      }),
      verdict: z
        .object({
          verdict: VerdictResultSchema,
          passed: z.int().nonnegative().nullable(),
          total: z.int().nonnegative().nullable(),
        })
        .nullable(),
    })
    .nullable()
    .optional(),
});
export type TrialView = z.infer<typeof TrialViewSchema>;

/** Cost guess before starting (§21.3 `--dry-run`): mean of finished trials of the same task size. */
export const TrialEstimateSchema = z.object({
  perVariantUsd: z.array(z.number().nonnegative().nullable()),
  totalUsd: z.number().nonnegative().nullable(),
  samples: z.int().nonnegative(),
  basis: z.enum(['history', 'none']),
});
export type TrialEstimate = z.infer<typeof TrialEstimateSchema>;

/** One group of `trial.stats` (§21.5). Few samples are a hint, not a finding. */
export const TrialStatsGroupSchema = z.object({
  model: z.string(),
  effort: z.string().nullable(),
  size: z.string().nullable(),
  samples: z.int().nonnegative(),
  passRate: z.number().min(0).max(1).nullable(),
  avgCostUsd: z.number().nonnegative().nullable(),
  avgDurationSec: z.number().nonnegative().nullable(),
  /** Fewer than 5 samples: shown greyed out. */
  lowSample: z.boolean(),
});
export type TrialStatsGroup = z.infer<typeof TrialStatsGroupSchema>;
