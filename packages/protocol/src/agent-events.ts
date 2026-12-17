import { z } from 'zod';
import { TimestampSchema } from './common.ts';
import { ConfidenceSchema, OriginSchema } from './enums.ts';
import { RunIdSchema } from './ids.ts';

/**
 * Agent-neutral events (§8.1). Each adapter maps its native signals (Claude Code hooks, stream-json,
 * screen heuristics) to these in `adapter.translate()`. Everything else in the daemon (policies,
 * chat dock, cost, PR attach) consumes only these and never reads raw agent fields.
 *
 * Shaped by the M0 spike (docs/spikes/M0.md §11). Freezes with issue #10.
 */
export const AgentEventSchema = z.discriminatedUnion('t', [
  z.object({
    t: z.literal('session_started'),
    sessionRef: z.string(),
    /** Claude SessionStart.source. `fork` means a resume did not continue in place. */
    source: z.enum(['startup', 'resume', 'fork', 'clear', 'compact']),
  }),
  /**
   * Input that starts or joins a turn, including messages the daemon delivered. A message sent while
   * the agent works lands between tool calls of the *same* turn (`midTurn: true`), so one turn_ended
   * can follow several user_input events.
   */
  z.object({
    t: z.literal('user_input'),
    text: z.string(),
    /** The msg_id the daemon sent through the inbox, when it can be matched. */
    msgId: z.string().optional(),
    midTurn: z.boolean(),
    /** Set when the daemon can match the input to a message it delivered. */
    origin: OriginSchema.optional(),
  }),
  z.object({ t: z.literal('turn_started') }),
  /** Intermediate assistant text. Only headless runs produce it; interactive runs get lastMessage. */
  z.object({ t: z.literal('assistant_text'), text: z.string() }),
  z.object({
    t: z.literal('tool_call'),
    name: z.string(),
    /**
     * Ids a `needs_approval` for this same call would have carried: the call ran, so a permission
     * ask for it was answered elsewhere (in the agent's own dialog).
     */
    answers: z.array(z.string()).optional(),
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
  /**
   * The agent is stopped at a screen the daemon must not answer by keystroke (e.g. Claude's
   * workspace trust dialog, whose default choice exits). The daemon raises an ask instead.
   * `network` (1.8.0): a sandboxed command was refused a host and the agent's own prompt, which
   * no hook can answer, waits for the person; `detail` is the host when known.
   */
  z.object({
    t: z.literal('blocked'),
    kind: z.enum(['workspace_trust', 'network']),
    detail: z.string().optional(),
  }),
  z.object({
    t: z.literal('error'),
    kind: z.enum(['rate_limit', 'api', 'auth', 'other']),
    message: z.string(),
    retryable: z.boolean(),
  }),
  /** Esc/Ctrl+C, the Interrupt hook, or a headless interrupt (result.subtype=error_during_execution). */
  z.object({ t: z.literal('interrupted') }),
  z.object({
    t: z.literal('session_ended'),
    /** Agent-specific reason, e.g. Claude's `prompt_input_exit`. Informational only. */
    reason: z.string().optional(),
  }),
  /**
   * Cost and context. Values are cumulative for the session; consumers diff them. Interactive runs
   * get these from statusLine, which fires on activity only (not periodically, not while idle);
   * headless runs get them from the stream's result events.
   */
  z.object({
    t: z.literal('usage'),
    source: z.enum(['statusline', 'stream']),
    /** Client-side estimate (statusLine) rather than the stream's reported value. */
    estimate: z.boolean(),
    costUsd: z.number().nonnegative().optional(),
    tokensIn: z.int().nonnegative().optional(),
    tokensOut: z.int().nonnegative().optional(),
    ctxTokens: z.int().nonnegative().optional(),
    ctxWindow: z.int().positive().optional(),
    /** The agent's own percentage. It may be relative to the auto-compact threshold, not ctxWindow. */
    ctxPct: z.number().min(0).max(100).optional(),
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
