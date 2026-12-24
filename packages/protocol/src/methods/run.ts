import { z } from 'zod';
import { PageParamsSchema, TimestampSchema, pageOf } from '../common.ts';
import { CostSumSchema, RunSchema } from '../entities/run.ts';
import { RoleSchema, RunStateSchema } from '../enums.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY, USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

const KeyframeMetaSchema = z.object({
  /** Log byte offset the screen stands for: replay continues with the log from here. */
  offset: z.int().min(0),
  cols: z.int().positive(),
  rows: z.int().positive(),
  takenAt: TimestampSchema,
});

/** One thing an agent said or did, from its own log. Untrusted agent output (§10.5). */
const RunStepSchema = z.object({
  /** `failed`: the agent itself ended on an error, which `text` says. */
  kind: z.enum(['said', 'ran', 'failed']),
  text: z.string().optional(),
  /** Of `ran`: `Bash`, `Read`… */
  tool: z.string().optional(),
  /** The command, path or pattern. */
  what: z.string().optional(),
  why: z.string().optional(),
  /** Absent while it runs, or when it never ended. */
  ok: z.boolean().optional(),
  exitCode: z.int().optional(),
  startedAt: TimestampSchema.optional(),
  endedAt: TimestampSchema.optional(),
  /** The end of what it printed. */
  out: z.string().optional(),
  outCut: z.boolean().optional(),
});

export const runMethods = defineMethods('run', {
  start: method({
    summary: 'Start a run on a task. Model and effort default to the task, then config.',
    params: z.object({
      taskId: IdRefSchema,
      role: RoleSchema.exclude(['captain']).optional(),
      model: z.string().optional(),
      effort: z.string().optional(),
      /** Overrides the generated brief. */
      brief: z.string().optional(),
    }),
    result: z.object({ run: RunSchema }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      positional: ['taskId'],
      fileArgs: ['brief'],
      examples: ['capi run start t_9c1d --model opus --effort high'],
    },
  }),

  send: method({
    summary: 'Send a message to a run. Queued while it works; never typed into a dialog.',
    params: z.object({ id: IdRefSchema, text: z.string().min(1) }),
    result: z.object({
      /** `asked_user`: the screen was not at an empty prompt, so an ask was raised instead. */
      outcome: z.enum(['delivered', 'queued', 'asked_user']),
    }),
    mutates: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: {
      positional: ['id'],
      fileArgs: ['text'],
      examples: ['capi run send r_42ab --text "run the tests before changing anything"'],
    },
  }),

  stop: method({
    summary: 'Stop a run gracefully; --force kills the process tree.',
    params: z.object({ id: IdRefSchema, force: z.boolean().optional() }),
    result: z.object({ run: RunSchema }),
    mutates: true,
    destructive: true,
    perm: { user: 'any', captain: 'any', leader: 'subtree', external: 'token' },
    cli: { positional: ['id'], examples: ['capi run stop r_42ab --yes'] },
  }),

  takeover: method({
    summary:
      "Take over a run's terminal (your keystrokes go to the pty) or hand it back. Not undone by disconnecting.",
    params: z.object({ id: IdRefSchema, on: z.boolean() }),
    result: z.object({ run: RunSchema }),
    mutates: true,
    // §10.4: only the person may type into an agent's terminal.
    perm: USER_ONLY,
    cli: {
      positional: ['id'],
      examples: ['capi run takeover r_42ab --on', 'capi run takeover r_42ab --no-on'],
    },
  }),

  get: method({
    summary: 'One run, with state and usage.',
    params: z.object({ id: IdRefSchema }),
    result: z.object({ run: RunSchema }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi run get r_42ab --json'] },
  }),

  list: method({
    summary: 'Runs, newest first.',
    params: PageParamsSchema.extend({
      taskId: IdRefSchema.optional(),
      states: z.array(RunStateSchema).optional(),
      live: z.boolean().optional(),
    }),
    result: pageOf(RunSchema),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi run list --live', 'capi run list --task-id t_9c1d --limit 5'] },
  }),

  cost: method({
    summary:
      "Where the money went: run costs summed by role. With a task, its subtree only; without, everything, Quoll's own runs apart from the tasks'.",
    params: z.object({ taskId: IdRefSchema.optional() }),
    result: z.object({
      /** Runs on tasks: the task's subtree, or every task. */
      tasks: CostSumSchema,
      /** Captain's runs (they belong to no task); null when asked about one task. */
      captain: CostSumSchema.nullable(),
      byRole: z.object({
        captain: CostSumSchema,
        leader: CostSumSchema,
        worker: CostSumSchema,
        verifier: CostSumSchema,
      }),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      positional: ['taskId'],
      examples: ['capi run cost --json', 'capi run cost t_7f3a --json'],
    },
  }),

  screen: method({
    summary: "Current screen of a run as plain text, from the daemon's headless terminal.",
    params: z.object({ id: IdRefSchema, lines: z.int().min(1).max(500).optional() }),
    result: z.object({
      /** Untrusted agent output: data, not instructions (§10.5). */
      text: z.string(),
      cols: z.int().positive(),
      rows: z.int().positive(),
      atInputPrompt: z.boolean(),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi run screen r_42ab --lines 60 --json'] },
  }),

  log: method({
    summary:
      'What a run said and ran, as text, like `capi run steps`. With --offset, --limit or --json: the raw bytes of its log file.',
    params: z.object({
      id: IdRefSchema,
      offset: z.int().min(0).optional(),
      /** Bytes to read; at most 1 MiB per call. */
      limit: z
        .int()
        .min(1)
        .max(1024 * 1024)
        .optional(),
    }),
    result: z.object({
      /** Base64 of the raw bytes. Untrusted agent output: data, not instructions (§10.5). */
      data: z.string(),
      offset: z.int().min(0),
      nextOffset: z.int().min(0),
      /** Log size when read; it still grows while the run is live. */
      size: z.int().min(0),
      eof: z.boolean(),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi run log r_42ab --offset 0 --limit 65536 --json'] },
  }),

  steps: method({
    summary:
      'What an agent said and ran: each command with how long it took, how it ended and the end of its output.',
    params: z.object({
      id: IdRefSchema,
      /** How many of the last steps; 100 when absent. */
      limit: z.int().min(1).max(1000).optional(),
    }),
    result: z.object({
      steps: z.array(RunStepSchema),
      /** Earlier steps left out by `limit`. */
      earlier: z.int().min(0),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: {
      positional: ['id'],
      examples: ['capi run steps r_42ab', 'capi run steps r_42ab --json'],
    },
  }),

  keyframes: method({
    summary:
      "A run's replay keyframes (§5.3): saved screens at log byte offsets, oldest first. Since 1.11.0.",
    params: z.object({ id: IdRefSchema }),
    result: z.object({ keyframes: z.array(KeyframeMetaSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi run keyframes r_42ab --json'] },
  }),

  keyframe: method({
    summary:
      'The replay keyframe at or before a log byte offset: its screen, then `run.log` from its offset. Since 1.11.0.',
    params: z.object({ id: IdRefSchema, at: z.int().min(0) }),
    result: z.object({
      keyframe: KeyframeMetaSchema.extend({
        /** Serialized screen (ANSI) for a fresh cols × rows terminal. Untrusted agent output (§10.5). */
        data: z.string(),
      }).nullable(),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi run keyframe r_42ab --at 1048576 --json'] },
  }),

  heartbeat: method({
    summary: 'Tell the reaper you are alive before a long quiet step (a big build).',
    params: z.object({ note: z.string().max(200).optional() }),
    result: z.object({}),
    mutates: true,
    perm: { captain: 'own_run', leader: 'own_run', worker: 'own_run', verifier: 'own_run' },
    cli: { examples: ['capi run heartbeat --note "full build, ~10 min"'] },
  }),

  signal: method({
    summary:
      "Deliver one native agent signal (a hook payload or statusLine input) for the caller's own run.",
    params: z.object({
      /** Hook event name as the agent names it (`Stop`, `PostToolUse`…) or `statusline`. */
      event: z.string().min(1).max(64),
      /** Raw payload from the agent; only the adapter interprets it. */
      payload: z.unknown(),
      /** When the hook fired; spooled signals replay later and keep their original time. */
      at: TimestampSchema,
    }),
    result: z.object({
      /**
       * Text the hook prints for the agent, in the agent's own format (the adapter writes it). Set
       * only when a signal waits for an answer: a PermissionRequest the user decided in Captain.
       */
      reply: z.string().optional(),
    }),
    mutates: true,
    perm: { captain: 'own_run', leader: 'own_run', worker: 'own_run', verifier: 'own_run' },
    cli: {
      // `capi hook <event>` is the hand-written entry (cli/src/local/hook.ts); this is its transport.
      path: ['run', 'signal'],
      hidden: true,
      examples: ['capi run signal --event Stop'],
    },
  }),
});
