import { z } from 'zod';
import { RunIdSchema, SourceIdSchema, TokenIdSchema } from './ids.ts';

/** All timestamps are UTC ISO-8601 strings; local time is a UI concern. */
export const TimestampSchema = z.iso.datetime({ offset: false });
export type Timestamp = z.infer<typeof TimestampSchema>;

/**
 * Who did something, as recorded in events.actor: `user`, `captain`, `system`, `external`,
 * `run:<runId>` or `token:<tokenId>`. Captain is also a run; `captain` is kept for readability
 * of events and is equivalent to `run:<captain run id>`.
 */
export const ActorSchema = z.union([
  z.enum(['user', 'captain', 'system', 'external']),
  z.templateLiteral(['run:', RunIdSchema]),
  z.templateLiteral(['token:', TokenIdSchema]),
  /** A polled source reporting what it saw (§14.3). */
  z.templateLiteral(['source:', SourceIdSchema]),
]);
export type Actor = z.infer<typeof ActorSchema>;

export const PageParamsSchema = z.object({
  limit: z.int().min(1).max(500).optional(),
  cursor: z.string().optional(),
});

export const pageOf = <T extends z.ZodType>(item: T) =>
  z.object({
    items: z.array(item),
    nextCursor: z.string().nullable(),
  });
