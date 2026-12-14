import { z } from 'zod';

/** stream-json lines from `claude -p --output-format stream-json` (spike §3). Loose on purpose. */
export const StreamAssistantSchema = z.looseObject({
  type: z.literal('assistant'),
  message: z.looseObject({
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
});
