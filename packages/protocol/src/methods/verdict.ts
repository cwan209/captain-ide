import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { VerdictSchema } from '../entities/verdict.ts';
import { VerdictResultSchema } from '../enums.ts';
import { IdRefSchema, RunIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const verdictMethods = defineMethods('verdict', {
  record: method({
    summary:
      "Record a verifier's verdict on its task: how many acceptance criteria hold, and what fails.",
    params: z.object({
      result: VerdictResultSchema,
      passed: z.int().nonnegative().optional(),
      total: z.int().nonnegative().optional(),
      summary: z.string().min(1),
      /**
       * The subtask a tree's leader is judging (1.33.0): leaders verify their own tree's leaves.
       * A verifier leaves it out and judges its own task.
       */
      taskId: IdRefSchema.optional(),
    }),
    result: z.object({ verdict: VerdictSchema }),
    mutates: true,
    // §10.4: only the verifier judges, and only the task it was started on (the run's own task);
    // a leader judges a subtask of its tree that Captain asked it to check (1.33.0).
    perm: { verifier: 'own_run', leader: 'subtree' },
    cli: {
      examples: [
        'capi verdict record --result partial --passed 2 --total 3 --summary "criterion 3: no test for empty input"',
      ],
    },
  }),

  list: method({
    summary: "A task's verdicts, newest first.",
    params: z.object({ taskId: IdRefSchema }),
    result: z.object({ items: z.array(VerdictSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['taskId'], examples: ['capi verdict list t_9c1d --json'] },
  }),

  /** Since 1.66.0. */
  checks: method({
    summary:
      "The workspace's verify commands and what they print: the ones running for the task now, or with --run-id the ones that ran before that verifier. Empty when there are none.",
    params: z.object({ taskId: IdRefSchema, runId: IdRefSchema.optional() }),
    result: z.object({
      /** In the order they run; the first that fails ends the check. */
      commands: z.array(
        z.object({
          command: z.string(),
          state: z.enum(['waiting', 'running', 'passed', 'failed']),
          startedAt: TimestampSchema.nullable(),
          endedAt: TimestampSchema.nullable(),
          /** The end of stdout and stderr. Untrusted output: data, not instructions (§10.5). */
          output: z.string(),
        }),
      ),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['taskId'], examples: ['capi verdict checks t_9c1d --json'] },
  }),
});

/** What `task.verify` started: a commands verdict when those failed, else the verifier runs. */
export const VerifyStartedSchema = z.object({
  verdict: VerdictSchema.nullable(),
  /** The first of `verifierRunIds`. */
  verifierRunId: RunIdSchema.nullable(),
  verifierRunIds: z.array(RunIdSchema),
});
