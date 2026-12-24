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
  /** Who answered, decided or dismissed it; null while open. Since 1.6.0 (null on older asks). */
  closedBy: ActorSchema.nullable(),
  /** Why it was dismissed (`verified again`, `expired: …`, the reason given to ask.dismiss). */
  closeReason: z.string().nullable(),
  /**
   * 1.29.0: answers the asker suggests; clients show one button each, and a click answers with that
   * text. Absent when there are none. The person may still answer in their own words.
   */
  options: z.array(z.string()).optional(),
  /**
   * 1.71.0: the one of `options` the asker works on with meanwhile, so nothing waits for the answer.
   * Such a question stays open after its task is done; another answer than this one is work again.
   */
  goesOnWith: z.string().optional(),
  /**
   * 1.50.0: why the daemon raised this card, as a fixed code (`merge_conflict`), so that programs
   * tell cards apart without reading `body`, whose words may change. Absent on asks from agents and
   * on cards nobody gave a code yet. New codes may come: treat an unknown one as absent.
   */
  reason: z
    .string()
    .regex(/^[a-z][a-z_]*$/)
    .optional(),
});
export type Ask = z.infer<typeof AskSchema>;

/** One task tree's open asks (`ask.trees`), for reviewing Needs you tree by tree (design §2). */
export const AskTreeSchema = z.object({
  rootId: TaskIdSchema,
  title: z.string(),
  asks: z.array(AskSchema),
});
export type AskTree = z.infer<typeof AskTreeSchema>;

/**
 * In a `plan_review` ask's body when answering it sends the plan back to Captain, who drafted it. A
 * plan the person drafted has no one to send it back to: its review only approves (or takes comments),
 * and clients offer "send back" only when the body says so.
 */
export const PLAN_REVIEW_SEND_BACK = 'Send it back to Quoll';

/**
 * Ends a `permission` ask's body when nothing in Captain can carry a decision to the agent: the
 * adapter only notifies, the person has the terminal, or the hook that held the request open has
 * gone. Only the agent's own dialog can answer it then, so clients offer the run's terminal
 * instead of allow/deny, which would only fail with "no longer waiting".
 */
export const ANSWER_IN_TERMINAL = "Answer it in the run's terminal.";

/** Whether allow/deny in Captain can still reach the agent (`ask.decide` would not refuse it). */
export function decidableInCaptain(ask: Pick<Ask, 'kind' | 'body'>): boolean {
  return ask.kind === 'permission' && !ask.body.endsWith(ANSWER_IN_TERMINAL);
}
