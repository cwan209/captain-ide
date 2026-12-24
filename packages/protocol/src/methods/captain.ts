import { z } from 'zod';
import { PageParamsSchema, TimestampSchema, pageOf } from '../common.ts';
import { CaptainMessageSchema, CaptainModeSchema, CheckpointSchema } from '../entities/captain.ts';
import { RunSchema } from '../entities/run.ts';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** The person and Captain itself read the dock; other agents have no business in it. */
const DOCK_READERS = { user: 'any', captain: 'any' } as const;

export const captainMethods = defineMethods('captain', {
  status: method({
    summary: 'The Captain run, if any, and whether it is in the dock or a terminal.',
    params: z.object({}),
    result: z.object({
      run: RunSchema.nullable(),
      mode: CaptainModeSchema,
      /** Inputs written to Captain whose turn has not ended yet. */
      pendingTurns: z.int().nonnegative(),
      lastCheckpointAt: TimestampSchema.nullable(),
    }),
    mutates: false,
    perm: { user: 'any', captain: 'any', leader: 'any', worker: 'any', verifier: 'any' },
    cli: { examples: ['capi captain status --json'] },
  }),

  send: method({
    summary:
      "Talk to Captain from the dock. Starts Captain (or resumes its session) if it isn't running.",
    params: z.object({ text: z.string().min(1).max(100_000) }),
    result: z.object({
      turnId: z.string(),
      runId: RunSchema.shape.id,
      outcome: z.enum(['delivered', 'queued', 'asked_user']),
    }),
    mutates: true,
    // Agents reach Captain through asks and run events, which the daemon tags `agent` (§11).
    perm: USER_ONLY,
    cli: {
      positional: ['text'],
      fileArgs: ['text'],
      examples: ['capi captain send "what is blocked right now?"'],
    },
  }),

  /** 1.37. */
  recall: method({
    summary:
      "Take back the person's newest message Captain has not answered. Its text comes back to edit and resend.",
    params: z.object({
      /** The message meant: refused when a newer one took its place. */
      text: z.string().min(1).max(100_000).optional(),
    }),
    result: z.object({
      /** Its row in the history; null when it was still waiting and never got one. */
      messageId: CaptainMessageSchema.shape.id.nullable(),
      text: z.string(),
      /**
       * withdrawn: Captain does not see it. stopped: Captain had started on it, so its turn was
       * stopped, but it has read the message and what it already did stays done.
       */
      outcome: z.enum(['withdrawn', 'stopped']),
    }),
    mutates: true,
    perm: USER_ONLY,
    cli: { examples: ['capi captain recall --json'] },
  }),

  say: method({
    summary:
      'Captain only: show the person a message in the dock. The way Captain decides to interrupt them; everything else it does stays folded.',
    params: z.object({ text: z.string().min(1).max(20_000) }),
    result: z.object({ message: CaptainMessageSchema }),
    mutates: true,
    perm: { captain: 'own_run' },
    cli: {
      positional: ['text'],
      fileArgs: ['text'],
      examples: ['capi captain say "PR #12 is green and waiting for your review"'],
    },
  }),

  /** 1.60. */
  pr: method({
    summary:
      'Captain only: do the one thing the person asked for on a PR (approve, merge, close, comment, label), without a task. Refused unless their own recent message, or their answer to a card naming the PR, plainly says so. The chat shows a line about it.',
    params: z.object({
      action: z.enum(['approve', 'merge', 'close', 'comment', 'label']),
      url: z.url({ protocol: /^https$/ }).max(500),
      /** Copied from the person's message or answer: which of them this rests on. */
      words: z.string().min(1).max(2000),
      /** The comment or the label, word for word as the person gave it. */
      text: z.string().min(1).max(20_000).optional(),
    }),
    result: z.object({
      url: z.string(),
      action: z.string(),
      /** The line the person sees in the chat. */
      said: z.string(),
      /** The message or card it rests on. */
      source: z.string(),
    }),
    mutates: true,
    perm: { captain: 'own_run' },
    cli: {
      positional: ['action', 'url'],
      examples: [
        `capi captain pr approve https://github.com/acme/app/pull/12 --words "12 looks good, approve it"`,
      ],
    },
  }),

  history: method({
    summary: 'Dock messages, oldest first. Pages go backwards: the cursor gives older messages.',
    params: PageParamsSchema,
    result: pageOf(CaptainMessageSchema),
    mutates: false,
    perm: DOCK_READERS,
    cli: { examples: ['capi captain history --limit 50 --json'] },
  }),

  raw: method({
    summary:
      "Captain's raw stream events from its run logs, newest last (the dock's escape hatch).",
    params: z.object({
      runId: RunSchema.shape.id.optional(),
      limit: z.int().min(1).max(2000).optional(),
    }),
    result: z.object({
      runId: RunSchema.shape.id.nullable(),
      /** Untrusted agent output (§10.5). */
      events: z.array(z.object({ line: z.int().nonnegative(), data: z.unknown() })),
      truncated: z.boolean(),
    }),
    mutates: false,
    perm: DOCK_READERS,
    cli: { examples: ['capi captain raw --limit 200 --json'] },
  }),

  terminal: method({
    summary:
      'Open Captain in an interactive terminal (`on`), or return it to the dock. Same session either way.',
    params: z.object({ on: z.boolean() }),
    result: z.object({ run: RunSchema, mode: CaptainModeSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: { examples: ['capi captain terminal --on', 'capi captain terminal --no-on'] },
  }),

  checkpoint: method({
    summary:
      'Write a checkpoint: your note plus a digest of the tree, open asks and recent decisions. With rotate (default), this session ends after the current turn and a fresh one starts from it.',
    params: z.object({
      /** What matters now that the digest can't see: intentions, half-made plans, promises. */
      note: z.string().min(1).max(20_000),
      rotate: z.boolean().optional(),
    }),
    result: z.object({
      checkpoint: CheckpointSchema,
      /** Files written: the digest (markdown) and the task snapshot (§5.7). */
      files: z.array(z.string()),
      /** pending: after Captain's current turn. none: rotate was off or Captain isn't running. */
      rotation: z.enum(['none', 'pending', 'done']),
    }),
    mutates: true,
    perm: DOCK_READERS,
    cli: {
      examples: [
        `capi captain checkpoint --note "Auth refactor half done; waiting on Luke about token TTL" --json`,
      ],
    },
  }),

  prime: method({
    summary: 'The brief a fresh Captain session starts from: the latest checkpoint, or nothing.',
    params: z.object({}),
    result: z.object({ text: z.string(), checkpointId: CheckpointSchema.shape.id.nullable() }),
    mutates: false,
    perm: DOCK_READERS,
    cli: { examples: ['capi captain prime --json'] },
  }),
});
