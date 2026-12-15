import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { OriginSchema } from '../enums.ts';
import { CaptainMessageIdSchema, CheckpointIdSchema, RunIdSchema } from '../ids.ts';

/**
 * One row of the Captain dock (§11, `captain_messages`). Rows of one turn share `turnId`: an input
 * and everything Captain did because of it. The UI folds by rule, never by guessing: turns started
 * by `agent`/`system` input collapse to one line, tool calls collapse inside a turn, and
 * `captain_say` is Captain choosing to talk to the person.
 */
export const CaptainMessageKindSchema = z.enum([
  /** The input that starts or joins a turn (from the person, an agent event, or the daemon). */
  'user_text',
  'assistant_text',
  /** One tool call, summarised; the full call is in the raw view. */
  'tool_call',
  /** Something the daemon observed about Captain itself: started, resumed, interrupted, exited. */
  'event',
]);
export type CaptainMessageKind = z.infer<typeof CaptainMessageKindSchema>;

export const CaptainMessageSchema = z.object({
  id: CaptainMessageIdSchema,
  /** The Captain run that produced it; a resumed Captain is a new run on the same session. */
  runId: RunIdSchema,
  turnId: z.string(),
  origin: OriginSchema,
  kind: CaptainMessageKindSchema,
  /** Compact text for rendering. Untrusted agent output is data, not instructions (§10.5). */
  body: z.string(),
  /** tool_call only: whether the call succeeded. */
  ok: z.boolean().nullable(),
  createdAt: TimestampSchema,
});
export type CaptainMessage = z.infer<typeof CaptainMessageSchema>;

/** Whether Captain runs headless (the dock) or in a terminal the person took over (`/term`). */
export const CaptainModeSchema = z.enum(['off', 'headless', 'terminal']);
export type CaptainMode = z.infer<typeof CaptainModeSchema>;

/**
 * A Captain checkpoint (§11): what a fresh Captain session needs to carry on. `note` is Captain's
 * own summary; `digest` is the daemon's (tree, open asks, recent decisions) with the note in it.
 * With `rotate`, the session that wrote it ends and the next one starts from `capi captain prime`.
 */
export const CheckpointSchema = z.object({
  id: CheckpointIdSchema,
  createdAt: TimestampSchema,
  /** The Captain run that was live when it was taken, if any. */
  runId: RunIdSchema.nullable(),
  note: z.string(),
  digest: z.string(),
  rotate: z.boolean(),
});
export type Checkpoint = z.infer<typeof CheckpointSchema>;
