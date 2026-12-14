import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { AskKindSchema, AskStateSchema } from '../enums.ts';
import { AskIdSchema, RunIdSchema, TaskIdSchema, WikiIdSchema } from '../ids.ts';

/** Who answers an ask (§5.4). Worker questions go to their leader first. */
export const RouteToSchema = z.union([
  z.enum(['user', 'captain']),
  z.templateLiteral(['leader:', RunIdSchema]),
]);
export type RouteTo = z.infer<typeof RouteToSchema>;

export const AskSchema = z.object({
  id: AskIdSchema,
  taskId: TaskIdSchema.nullable(),
  runId: RunIdSchema.nullable(),
  kind: AskKindSchema,
  routeTo: RouteToSchema,
  author: ActorSchema,
  body: z.string(),
  answer: z.string().nullable(),
  /** Set when answering a question produced a decision page (§5.6). */
  decisionWikiId: WikiIdSchema.nullable(),
  state: AskStateSchema,
  createdAt: TimestampSchema,
  answeredAt: TimestampSchema.nullable(),
});
export type Ask = z.infer<typeof AskSchema>;
