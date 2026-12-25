import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { CommentIdSchema, CommentThreadIdSchema, TaskIdSchema } from '../ids.ts';
import { MockupPageRefSchema } from './plan.ts';

/**
 * What a comment is on (§5.5): a field of a task, the plan prose of the task it is on
 * (`plan_prose`), the whole node (`node`, from the plan tree; no quote), or the mockup of its plan
 * (`mockup`, see `spot`; 1.75.0).
 */
export const CommentFieldSchema = z.enum([
  'title',
  'brief',
  'acceptance',
  'plan_prose',
  'node',
  'mockup',
]);
export type CommentField = z.infer<typeof CommentFieldSchema>;

/** What a thread is on: a plan comment's field, or `code`: lines of the task's diff (see `code`). */
export const CommentThreadFieldSchema = z.enum([...CommentFieldSchema.options, 'code']);
export type CommentThreadField = z.infer<typeof CommentThreadFieldSchema>;

/** The lines of a diff a code comment is on, numbered as in the diff the person was reading. */
export const CodeSpotSchema = z.object({
  /** The file's path in the task's repository (the new path of a renamed file). */
  path: z.string().min(1).max(1000),
  /** `new`: the file as the task leaves it. `old`: the file before, for a deleted line. */
  side: z.enum(['old', 'new']),
  line: z.int().positive(),
  /** Last line, inclusive; the same as `line` for one line. */
  endLine: z.int().positive(),
});
export type CodeSpot = z.infer<typeof CodeSpotSchema>;

/** Where on a plan's mockup the person clicked to comment (1.75.0). */
export const MockupSpotSchema = z.object({
  page: MockupPageRefSchema,
  /** The mockup they saw: a leader may have made another since. */
  hash: z
    .string()
    .regex(/^[0-9a-f]{64}$/)
    .optional(),
  /** A CSS path to the element; without it, the whole page. */
  at: z.string().min(1).max(1000).optional(),
  /** The point in that element, in thousandths of its width and height. */
  x: z.int().min(0).max(1000).optional(),
  y: z.int().min(0).max(1000).optional(),
  /** How wide the page was laid out, in CSS pixels: 390 is a phone. */
  width: z.int().min(1).max(10_000).optional(),
});
export type MockupSpot = z.infer<typeof MockupSpotSchema>;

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
  field: CommentThreadFieldSchema,
  /** Only on a `code` thread: where it was written. The lines may have moved since; `quote` has them. */
  code: CodeSpotSchema.optional(),
  /** Only on a `mockup` thread: where it was written (1.75.0). */
  spot: MockupSpotSchema.optional(),
  /** The text commented on; empty for `node`. On a `mockup`, the text of the element, if any. */
  quote: z.string(),
  /** A little text before and after the quote, to tell repeats apart. */
  prefix: z.string(),
  suffix: z.string(),
  state: CommentThreadStateSchema,
  /** A short category, e.g. a plan check's finding kind (`missing_work`); null for people's comments. */
  label: z.string().max(40).nullable(),
  /** Where the quote is now; null when orphaned, resolved and unmatched, or a `node`, `code` or `mockup` thread. */
  anchor: CommentAnchorSchema.nullable(),
  /** Oldest first; the first one opened the thread. */
  comments: z.array(CommentSchema).min(1),
  createdAt: TimestampSchema,
  updatedAt: TimestampSchema,
});
export type CommentThread = z.infer<typeof CommentThreadSchema>;
