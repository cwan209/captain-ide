import { z } from 'zod';
import { AskSchema } from '../entities/ask.ts';
import {
  TrialEstimateSchema,
  TrialSchema,
  TrialStateSchema,
  TrialStatsGroupSchema,
  TrialVariantSpecSchema,
  TrialViewSchema,
} from '../entities/trial.ts';
import { SizeSchema } from '../enums.ts';
import { IdRefSchema } from '../ids.ts';
import { CodeDiffSchema, MaxBytesSchema, RelPathSchema } from './code.ts';
import { READ_ANY, type PermRule } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/**
 * §21.4: user and Captain anywhere, a leader only in its own tree (and under
 * `trials.agentMaxBudgetUsd`, else an ask). Workers never start one: no recursive experiments.
 */
const TRIAL_PERM: PermRule = { user: 'any', captain: 'any', leader: 'subtree' };

/** Model trials (§21), since 1.19. */
export const trialMethods = defineMethods('trial', {
  start: method({
    summary:
      'Run one leaf task with several models / efforts side by side, each in its own worktree, all verified the same way.',
    params: z.object({
      taskId: IdRefSchema,
      /** `model` or `model:effort`; at most 4 after splitting commas. Needs this or `preset`. */
      variants: z.array(TrialVariantSpecSchema).min(1).max(4).optional(),
      /** A preset from config `trials.presets`; explicit flags override its fields. */
      preset: z.string().min(1).optional(),
      /** The whole trial's cap in USD, split evenly into each variant's cap. Required unless the preset has one. */
      budgetUsd: z.number().positive().optional(),
      /** The one verifier model every variant is judged by. */
      verifier: z.string().min(1).optional(),
    }),
    result: z.object({
      /**
       * null for a dry run (the global `--dry-run`: estimate only, nothing starts), or when a leader
       * went over its cap and an ask was raised instead.
       */
      trial: TrialSchema.nullable(),
      estimate: TrialEstimateSchema,
      ask: AskSchema.nullable(),
    }),
    mutates: true,
    perm: TRIAL_PERM,
    cli: {
      positional: ['taskId'],
      aliases: { budget: 'budgetUsd' },
      examples: [
        'capi trial start t_9c1d --variants opus:high,sonnet:medium --budget 6 --json',
        'capi trial start t_9c1d --preset quick --dry-run',
      ],
    },
  }),

  show: method({
    summary: 'One trial with its variants side by side: outcome, verdict, cost, time, diff size.',
    params: z.object({ trialId: IdRefSchema }),
    result: TrialViewSchema,
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['trialId'], examples: ['capi trial show tr_4a1b --json'] },
  }),

  list: method({
    summary: 'Trials, newest first.',
    params: z.object({ taskId: IdRefSchema.optional(), state: TrialStateSchema.optional() }),
    result: z.object({ items: z.array(TrialSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi trial list --task-id t_9c1d --json'] },
  }),

  stop: method({
    summary: "Stop a trial's running variants. What already ended is kept.",
    params: z.object({ trialId: IdRefSchema }),
    result: z.object({ trial: TrialSchema }),
    mutates: true,
    perm: TRIAL_PERM,
    cli: { positional: ['trialId'], examples: ['capi trial stop tr_4a1b'] },
  }),

  pick: method({
    summary:
      "Choose one variant: its branch becomes the task's branch, the other worktrees are removed and their branches kept 7 days.",
    params: z.object({
      trialId: IdRefSchema,
      variant: z.int().positive(),
      reason: z.string().min(1),
    }),
    result: z.object({ trial: TrialSchema, branch: z.string() }),
    mutates: true,
    perm: TRIAL_PERM,
    cli: {
      positional: ['trialId'],
      examples: ['capi trial pick tr_4a1b --variant 2 --reason "all criteria pass, cheapest"'],
    },
  }),

  diff: method({
    summary:
      "Compare two variants' changes (b omitted: variant a against the trial's base commit). With original: variant a against the task's own work (1.32.0).",
    params: z.object({
      trialId: IdRefSchema,
      a: z.int().positive(),
      b: z.int().positive().optional(),
      /** Compare variant a with the task's own work (the #0 baseline) instead of b (1.32.0). */
      original: z.boolean().optional(),
      path: RelPathSchema.optional(),
      maxBytes: MaxBytesSchema.optional(),
    }),
    result: CodeDiffSchema,
    mutates: false,
    perm: READ_ANY,
    cli: {
      positional: ['trialId', 'path'],
      examples: [
        'capi trial diff tr_4a1b --a 1 --b 2',
        'capi trial diff tr_4a1b --a 2 src/cache.ts',
        'capi trial diff tr_4a1b --a 2 --original',
      ],
    },
  }),

  presets: method({
    summary: "Trial presets from config, and today's trial spend against the daily cap.",
    params: z.object({}),
    result: z.object({
      defaultPreset: z.string().nullable(),
      presets: z.record(
        z.string(),
        z.object({
          variants: z.array(TrialVariantSpecSchema),
          verifier: z.string(),
          budgetUsd: z.number().positive(),
        }),
      ),
      dailyBudgetUsd: z.number().nonnegative(),
      agentMaxBudgetUsd: z.number().nonnegative(),
      spentTodayUsd: z.number().nonnegative(),
      remainingUsd: z.number().nonnegative(),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi trial presets --json'] },
  }),

  stats: method({
    summary: 'Past trials summed up by model × effort × task size. Small samples are a hint only.',
    params: z.object({
      size: SizeSchema.optional(),
      /** ISO-8601 time or a duration like `30d`. */
      since: z.string().min(1).optional(),
      model: z.string().min(1).optional(),
    }),
    result: z.object({ groups: z.array(TrialStatsGroupSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi trial stats --size M --since 30d --json'] },
  }),
});
