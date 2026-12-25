import { z } from 'zod';
import {
  CodeSpotSchema,
  CommentFieldSchema,
  CommentSchema,
  CommentThreadSchema,
  CommentThreadStateSchema,
  MockupSpotSchema,
} from '../entities/comment.ts';
import { IdRefSchema, RunIdSchema } from '../ids.ts';
import { READ_ANY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

const Body = z.string().min(1).max(10_000);
/** Who may comment where: people and Captain anywhere, agents on their own part of the tree. */
const WRITE = { user: 'any', captain: 'any', leader: 'subtree', worker: 'own_task' } as const;

export const commentMethods = defineMethods('comment', {
  add: method({
    summary:
      'Open a comment thread on quoted text of a task field (title, brief, acceptance, plan_prose), on the whole node or on a spot of the mockup.',
    params: z.object({
      taskId: IdRefSchema,
      field: CommentFieldSchema,
      /** The exact text commented on, as it is in the field now; omit for `node`. For `mockup`: the element's text. */
      quote: z.string().max(2000).optional(),
      /** Up to ~32 characters before / after the quote, when the quote appears more than once. */
      prefix: z.string().max(200).optional(),
      suffix: z.string().max(200).optional(),
      /** Only with `mockup`, and needed there (1.75.0). */
      spot: MockupSpotSchema.optional(),
      body: Body,
      /** A short category for the thread (a plan check's finding kind). */
      label: z.string().min(1).max(40).optional(),
    }),
    result: z.object({ thread: CommentThreadSchema }),
    mutates: true,
    perm: WRITE,
    cli: {
      positional: ['taskId'],
      fileArgs: ['body'],
      examples: [
        'capi comment add t_9c1d --field brief --quote "retry 3 times" --body "with backoff?"',
        'capi comment add t_9c1d --field node --body "split this in two"',
        `capi comment add t_9c1d --field mockup --spot '{"page":"#home"}' --body "calmer, please"`,
      ],
    },
  }),
  review: method({
    summary:
      "Comment on lines of a task's diff. The comments go to the agent that does the task as one message; a finished task is reopened for it.",
    params: z.object({
      taskId: IdRefSchema,
      comments: z
        .array(
          CodeSpotSchema.extend({
            /** The commented lines as the diff shows them, so they are found again once they move. */
            quote: z.string().max(4000),
            /** The lines right before and after them, to tell repeats apart. */
            prefix: z.string().max(4000).optional(),
            suffix: z.string().max(4000).optional(),
            body: Body,
          }),
        )
        .min(1)
        .max(100),
    }),
    result: z.object({
      threads: z.array(CommentThreadSchema),
      /**
       * Who has them: `agent` (the run `runId`, resumed if it had ended), `next_run` (no agent yet:
       * they are in the brief the task's next one gets) or `captain` (the agent was not reachable).
       */
      to: z.enum(['agent', 'next_run', 'captain']),
      runId: RunIdSchema.nullable(),
      /** The task was finished or being verified, and is back in todo. */
      reopened: z.boolean(),
    }),
    mutates: true,
    perm: { user: 'any', captain: 'any' },
    cli: {
      positional: ['taskId'],
      examples: [
        `capi comment review t_9c1d --comments '[{"path":"src/a.rs","side":"new","line":12,"endLine":12,"quote":"let n = 3;","body":"why 3?"}]'`,
      ],
    },
  }),
  reply: method({
    summary: 'Reply in a comment thread.',
    params: z.object({ threadId: IdRefSchema, body: Body }),
    result: z.object({ comment: CommentSchema, thread: CommentThreadSchema }),
    mutates: true,
    perm: WRITE,
    cli: {
      positional: ['threadId'],
      fileArgs: ['body'],
      examples: ['capi comment reply ct_4e1a --body "done: brief now says exponential backoff"'],
    },
  }),
  resolve: method({
    summary: 'Mark a thread resolved (it stays readable). Say what you changed in a reply first.',
    params: z.object({ threadId: IdRefSchema }),
    result: z.object({ thread: CommentThreadSchema }),
    mutates: true,
    perm: WRITE,
    cli: { positional: ['threadId'], examples: ['capi comment resolve ct_4e1a'] },
  }),
  reopen: method({
    summary: 'Reopen a resolved thread.',
    params: z.object({ threadId: IdRefSchema }),
    result: z.object({ thread: CommentThreadSchema }),
    mutates: true,
    perm: WRITE,
    cli: { positional: ['threadId'], examples: ['capi comment reopen ct_4e1a'] },
  }),
  list: method({
    summary:
      'Comment threads of a tree (rootId: every task under it, its deleted tasks included) or of one task.',
    // Exactly one of rootId / taskId (checked by the handler: the CLI needs a plain object).
    params: z.object({
      rootId: IdRefSchema.optional(),
      taskId: IdRefSchema.optional(),
      state: CommentThreadStateSchema.optional(),
    }),
    result: z.object({ threads: z.array(CommentThreadSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      examples: [
        'capi comment list --root-id t_7f3a --state open',
        'capi comment list --task-id t_9c1d --json',
      ],
    },
  }),
});
