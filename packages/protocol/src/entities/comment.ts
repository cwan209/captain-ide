import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { CommentIdSchema, CommentThreadIdSchema, TaskIdSchema } from '../ids.ts';

/**
 * What a comment is on (§5.5): a field of a task, the plan prose of the task it is on
 * (`plan_prose`), or the whole node (`node`, from the plan tree; no quote).
 */
export const CommentFieldSchema = z.enum(['title', 'brief', 'acceptance', 'plan_prose', 'node']);
export type CommentField = z.infer<typeof CommentFieldSchema>;

/**
 * `orphaned` is never stored: an open thread whose quote no longer appears in its field, or whose
 * task was deleted or archived, reads as orphaned. It comes back to `open` if the text does.
 */
export const CommentThreadStateSchema = z.enum(['open', 'resolved', 'orphaned']);
export type CommentThreadState = z.infer<typeof CommentThreadStateSchema>;

export const CommentSchema = z.object({
  id: CommentIdSchema,
  threadId: CommentThreadIdSchema,
  author: ActorSchema,
  body: z.string().min(1),
  createdAt: TimestampSchema,
});
export type Comment = z.infer<typeof CommentSchema>;

/** Where a thread's quote is in its field's current text, in UTF-16 code units (JS string indexes). */
export const CommentAnchorSchema = z.object({
  start: z.int().nonnegative(),
  end: z.int().nonnegative(),
});
export type CommentAnchor = z.infer<typeof CommentAnchorSchema>;

/**
 * A Confluence-style thread anchored to quoted text (§5.5). The anchor is (task, field, quote,
 * prefix, suffix), not an offset into PLAN.md, which is regenerated and would drift.
 */
export const CommentThreadSchema = z.object({
  id: CommentThreadIdSchema,
  taskId: TaskIdSchema,
  /** The top-level task of the tree the thread was made in: still listed there if its task is deleted. */
  rootId: TaskIdSchema,
  field: CommentFieldSchema,
  /** The text commented on; empty for `node`. */
  quote: z.string(),
  /** A little text before and after the quote, to tell repeats apart. */
  prefix: z.string(),
  suffix: z.string(),
  state: CommentThreadStateSchema,
  /** A short category, e.g. a plan check's finding kind (`missing_work`); null for people's comments. */
  label: z.string().max(40).nullable(),
  /** Where the quote is now; null when orphaned, resolved and unmatched, or a `node` thread. */
  anchor: CommentAnchorSchema.nullable(),
  /** Oldest first; the first one opened the thread. */
  comments: z.array(CommentSchema).min(1),
  createdAt: TimestampSchema,
  updatedAt: TimestampSchema,
});
export type CommentThread = z.infer<typeof CommentThreadSchema>;
