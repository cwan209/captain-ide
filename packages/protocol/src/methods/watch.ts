import { z } from 'zod';
import {
  ChangeSchema,
  MatchSchema,
  WatchActionKindSchema,
  WatchActionSchema,
  WatchSchema,
} from '../entities/source.ts';
import { IdRefSchema, SubscriptionIdSchema, TaskIdSchema } from '../ids.ts';
import { TimestampSchema } from '../common.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** Subscriptions (§14.4): what a task (or the user, globally) wants to hear about, and what to do. */
export const watchMethods = defineMethods('watch', {
  add: method({
    summary:
      'Subscribe a task (or, without one, the user) to source events. Matching and actions run as code.',
    params: z.object({
      taskId: IdRefSchema.optional(),
      /** Source name or id; omitted = any source. */
      source: z.string().min(2).max(40).optional(),
      match: MatchSchema,
      actions: z.array(WatchActionSchema).min(1),
      until: z.union([z.enum(['task_closed', 'forever']), TimestampSchema]).optional(),
    }),
    result: z.object({ subscription: WatchSchema }),
    mutates: true,
    // Global subscriptions (no task) are the user's and Captain's; agents subscribe their own tasks.
    perm: { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task' },
    cli: {
      examples: [
        `capi watch add --task-id t_9c1d --source gh-mine --match '{"kind":{"in":["pr.ci_failed"]},"data.number":{"eq":12}}' --actions '[{"do":"wake_run"},{"do":"wake_leader"}]'`,
      ],
    },
  }),

  list: method({
    summary: 'Subscriptions, optionally of one task.',
    params: z.object({ taskId: IdRefSchema.optional() }),
    result: z.object({ items: z.array(WatchSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi watch list --task-id t_9c1d --json'] },
  }),

  remove: method({
    summary: 'Remove a subscription.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ removed: z.boolean() }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task' },
    cli: { positional: ['id'], examples: ['capi watch remove sb_77aa'] },
  }),

  test: method({
    summary: 'Which subscriptions an event would hit and what each would do. Changes nothing.',
    params: z.object({
      source: z.string().min(2).max(40).optional(),
      event: ChangeSchema.partial({ observationKey: true, summary: true }),
    }),
    result: z.object({
      hits: z.array(
        z.object({
          subscriptionId: SubscriptionIdSchema,
          taskId: TaskIdSchema.nullable(),
          /** The actions after the trust rule: untrusted events never wake an agent (§22.4). */
          actions: z.array(WatchActionKindSchema),
        }),
      ),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      examples: [
        `capi watch test --event '{"kind":"pr.ci_failed","data":{"repo":"owner/repo","number":12,"trusted":true}}'`,
      ],
    },
  }),
});
