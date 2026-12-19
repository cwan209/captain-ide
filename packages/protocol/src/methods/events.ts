import { z } from 'zod';
import { ActorSchema } from '../common.ts';
import { EntityKindSchema, EventSchema } from '../events.ts';
import { AskStateSchema, RunStateSchema } from '../enums.ts';
import { TrialStateSchema } from '../entities/trial.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** Agent Bash tools time out at 2 minutes; waits stay below that and return a cursor (§10.3). */
export const MAX_WAIT_MS = 90_000;

export const WaitConditionSchema = z.discriminatedUnion('kind', [
  z.object({ kind: z.literal('run'), id: IdRefSchema, states: z.array(RunStateSchema).min(1) }),
  z.object({ kind: z.literal('ask'), id: IdRefSchema, states: z.array(AskStateSchema).min(1) }),
  /** Since 1.19: `capi wait --any tr_4:done`. */
  z.object({ kind: z.literal('trial'), id: IdRefSchema, states: z.array(TrialStateSchema).min(1) }),
]);
export type WaitCondition = z.infer<typeof WaitConditionSchema>;

export const eventsMethods = defineMethods('events', {
  tail: method({
    summary: 'Events after a sequence number, oldest first, paged.',
    params: z.object({
      since: z.int().nonnegative().optional(),
      limit: z.int().min(1).max(1000).optional(),
      actor: ActorSchema.optional(),
      entity: EntityKindSchema.optional(),
      entityId: IdRefSchema.optional(),
    }),
    result: z.object({ events: z.array(EventSchema), nextSince: z.int().nonnegative() }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi events tail --since 1200 --limit 200 --json'] },
  }),

  wait: method({
    summary: 'Wait until any condition holds, at most 90s. A timeout is a normal result (exit 8).',
    params: z.object({
      any: z.array(WaitConditionSchema).min(1).max(32),
      timeoutMs: z.int().min(0).max(MAX_WAIT_MS).optional(),
    }),
    result: z.object({
      outcome: z.enum(['met', 'run_ended_first', 'timeout']),
      /** Index into `any` of the condition that resolved the wait. */
      index: z.int().nonnegative().nullable(),
      /** Pass back as `since` to continue without missing events. */
      cursor: z.int().nonnegative(),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      path: ['wait'],
      examples: ['capi wait --any r_42ab:idle a_13ef:answered --timeout 90s'],
    },
  }),
});
