import { z } from 'zod';
import { ActorSchema } from '../common.ts';
import { ActorKindSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

export const IdentitySchema = z.object({
  actor: ActorSchema,
  kind: ActorKindSchema,
  runId: RunIdSchema.nullable(),
  taskId: TaskIdSchema.nullable(),
  /** Root of the subtree a leader may change. */
  scopeRootId: TaskIdSchema.nullable(),
  /** Method names this caller may call (scope still applies per resource). */
  allowedMethods: z.array(z.string()),
  limits: z.object({
    spawnsPerMinute: z.int().nonnegative(),
    maxTreeDepth: z.int().positive(),
    maxChildrenPerAgent: z.int().nonnegative(),
  }),
});
export type Identity = z.infer<typeof IdentitySchema>;

export const systemMethods = defineMethods('system', {
  whoami: method({
    summary:
      'Who am I: actor, role, task, permissions and limits. An agent should call this first.',
    params: z.object({}),
    result: IdentitySchema,
    mutates: false,
    perm: READ_ANY,
    cli: { path: ['whoami'], examples: ['cap whoami --json'] },
  }),
});
