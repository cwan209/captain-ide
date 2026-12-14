import { z } from 'zod';
import { TimestampSchema } from './common.ts';
import { ConfidenceSchema, OriginSchema } from './enums.ts';
import { RunIdSchema } from './ids.ts';

/**
 * Agent-neutral events (§8.1). Each adapter maps its native signals (Claude Code hooks, stream-json,
 * screen heuristics) to these in `adapter.translate()`. Everything else in the daemon (policies,
 * chat dock, cost, PR attach) consumes only these and never reads raw agent fields.
 *
 * v0: the M0 spike (claude --bg, message socket, headless resume) may still change this.
 */
export const AgentEventSchema = z.discriminatedUnion('t', [
  z.object({ t: z.literal('session_started'), sessionRef: z.string(), resumed: z.boolean() }),
  /** Input that starts or joins a turn, including messages the daemon injected. */
  z.object({
    t: z.literal('user_input'),
    text: z.string(),
    /** Set when the daemon can match the input to a message it delivered. */
    origin: OriginSchema.optional(),
  }),
  z.object({ t: z.literal('turn_started') }),
  /** Intermediate assistant text. Only headless runs produce it; interactive runs get lastMessage. */
  z.object({ t: z.literal('assistant_text'), text: z.string() }),
  z.object({
    t: z.literal('tool_call'),
    name: z.string(),
    /** One line for humans, e.g. "gh pr create → owner/repo#12". */
    summary: z.string(),
    ok: z.boolean().optional(),
    /** Structured facts worth acting on (e.g. a PR URL) without parsing raw tool output. */
    refs: z
      .array(z.object({ kind: z.enum(['pr', 'url', 'file', 'commit']), value: z.string() }))
      .optional(),
  }),
  z.object({
    t: z.literal('turn_ended'),
    /** The final reply of the turn. */
    lastMessage: z.string().optional(),
    /** The turn ended but background work is still running: idle, not finished. */
    backgroundWork: z.boolean(),
  }),
  z.object({
    t: z.literal('needs_approval'),
    /** Correlates the decision when the adapter can answer (`capabilities.approvals = 'decide'`). */
    requestId: z.string(),
    tool: z.string(),
    detail: z.string(),
  }),
  z.object({
    t: z.literal('error'),
    kind: z.enum(['rate_limit', 'api', 'auth', 'other']),
    message: z.string(),
    retryable: z.boolean(),
  }),
  z.object({ t: z.literal('interrupted') }),
  z.object({
    t: z.literal('session_ended'),
    reason: z.enum(['exit', 'clear', 'logout', 'other']).optional(),
  }),
  z.object({
    t: z.literal('usage'),
    costUsd: z.number().nonnegative().optional(),
    costIsEstimate: z.boolean().optional(),
    tokensIn: z.int().nonnegative().optional(),
    tokensOut: z.int().nonnegative().optional(),
    ctxUsed: z.int().nonnegative().optional(),
    ctxLimit: z.int().positive().optional(),
  }),
]);
export type AgentEvent = z.infer<typeof AgentEventSchema>;
export type AgentEventType = AgentEvent['t'];

/** What the daemon records per translated event: where it came from and how sure we are. */
export const AgentEventEnvelopeSchema = z.object({
  runId: RunIdSchema,
  ts: TimestampSchema,
  source: z.enum(['hook', 'stream', 'screen']),
  confidence: ConfidenceSchema,
  /** Byte range of the raw input in the run log, for "show raw". */
  raw: z.object({ from: z.int().nonnegative(), to: z.int().nonnegative() }).optional(),
  event: AgentEventSchema,
});
export type AgentEventEnvelope = z.infer<typeof AgentEventEnvelopeSchema>;
