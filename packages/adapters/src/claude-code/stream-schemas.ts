import { z } from 'zod';

/** stream-json lines from `claude -p --output-format stream-json` (spike §3). Loose on purpose. */
export const StreamAssistantSchema = z.looseObject({
  type: z.literal('assistant'),
  /** Set on a subagent's messages: their usage is the subagent's context, not the run's. */
  parent_tool_use_id: z.string().nullable().optional(),
  message: z.looseObject({
    model: z.string().optional(),
    /** The API call's usage: input plus cache tokens is what the context holds now. */
    usage: z
      .looseObject({
        input_tokens: z.number().nonnegative().optional(),
        cache_creation_input_tokens: z.number().nonnegative().optional(),
        cache_read_input_tokens: z.number().nonnegative().optional(),
      })
      .optional(),
    content: z.array(
      z.union([
        z.looseObject({ type: z.literal('text'), text: z.string() }),
        z.looseObject({ type: z.string() }),
      ]),
    ),
  }),
});

export const StreamResultSchema = z.looseObject({
  type: z.literal('result'),
  subtype: z.string().optional(),
  /** Cumulative for the session: the second turn reports more than the first (spike §3). */
  total_cost_usd: z.number().nonnegative().optional(),
  /** Per model; `contextWindow` is the window Claude Code runs that model with. */
  modelUsage: z
    .record(z.string(), z.looseObject({ contextWindow: z.number().positive().optional() }))
    .optional(),
});
