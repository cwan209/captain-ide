import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { RoleSchema, RunStateSchema, TaskIntentSchema } from '../enums.ts';
import { RunIdSchema, TaskIdSchema } from '../ids.ts';

/**
 * What a stretch of a task's time was spent on (`task.report`). `llm` costs tokens; `tool` is
 * deterministic work the agent ran (a script, a file read or edit); `subagent` is a model the agent
 * started through a tool; `wait_person` waits on an ask; `idle` is a live run with nothing to do
 * (a leader waiting for its workers); `captain` is the daemon's own work (queue, start, merge).
 */
export const ReportSegmentKindSchema = z.enum([
  'llm',
  'tool',
  'subagent',
  'wait_person',
  'idle',
  'captain',
]);
export type ReportSegmentKind = z.infer<typeof ReportSegmentKindSchema>;

export const ReportTokensSchema = z.object({
  input: z.int().nonnegative(),
  output: z.int().nonnegative(),
  cacheRead: z.int().nonnegative(),
  cacheWrite: z.int().nonnegative(),
});
export type ReportTokens = z.infer<typeof ReportTokensSchema>;

export const ReportSegmentSchema = z.object({
  kind: ReportSegmentKindSchema,
  start: TimestampSchema,
  end: TimestampSchema,
  ms: z.int().nonnegative(),
  /** One line: the command, the file, the model. Untrusted agent output (§10.5). */
  label: z.string(),
  tool: z.string().nullable(),
  model: z.string().nullable(),
  tokens: ReportTokensSchema.nullable(),
  /** The run's cost shared out by token price weight: an estimate, the run's total is exact. */
  costUsd: z.number().nonnegative().nullable(),
  ok: z.boolean().nullable(),
  /** Several short segments of one kind merged to keep the report readable. */
  merged: z.int().positive().optional(),
});
export type ReportSegment = z.infer<typeof ReportSegmentSchema>;

/**
 * Time is agent time: each run's span is split once (a stretch counts for one kind only, the first
 * of wait_person, llm, subagent, tool, captain, idle), then runs add up. Parallel runs therefore
 * add up to more than `wallMs`.
 */
export const ReportTotalsSchema = z.object({
  wallMs: z.int().nonnegative(),
  llmMs: z.int().nonnegative(),
  toolMs: z.int().nonnegative(),
  subagentMs: z.int().nonnegative(),
  waitPersonMs: z.int().nonnegative(),
  idleMs: z.int().nonnegative(),
  captainMs: z.int().nonnegative(),
  tokens: ReportTokensSchema,
  costUsd: z.number().nonnegative(),
  costIsEstimate: z.boolean(),
  runs: z.int().nonnegative(),
  llmCalls: z.int().nonnegative(),
  toolCalls: z.int().nonnegative(),
});
export type ReportTotals = z.infer<typeof ReportTotalsSchema>;

/**
 * A session's first model call (1.34.0): the prompt every session reads before it does anything
 * (Claude Code's own prompt, tool definitions, skills, settings, the role prompt and the brief).
 * `warm`: most of it was read from a cache another session wrote, so it cost little.
 */
export const ReportStartupSchema = z.object({
  tokens: ReportTokensSchema,
  /** Its share of the run's cost by token price weight: an estimate. */
  costUsd: z.number().nonnegative().nullable(),
  warm: z.boolean(),
});
export type ReportStartup = z.infer<typeof ReportStartupSchema>;

/**
 * Later model calls that wrote the session's context to the cache again because the cache had
 * expired (a long wait between turns), instead of reading it (1.34.0).
 */
export const ReportRewarmSchema = z.object({
  calls: z.int().positive(),
  /** Tokens written again that a warm cache would have read. */
  tokens: z.int().nonnegative(),
  costUsd: z.number().nonnegative().nullable(),
});
export type ReportRewarm = z.infer<typeof ReportRewarmSchema>;

/**
 * One part of a session's opening prompt (1.35.0). `tokens` is estimated from the part's text and
 * scaled so the parts add up to the exact first request.
 */
export const ReportContextPartSchema = z.object({
  kind: z.enum(['tool', 'system', 'role', 'attachment', 'brief', 'other']),
  /** The tool's name for `tool`, else what the part is (e.g. `skill list`). */
  name: z.string(),
  tokens: z.int().nonnegative(),
  /** Reading it in the first request, warm or cold. */
  startUsd: z.number().nonnegative().nullable(),
  /** Reading it again, from the cache, in every later request. */
  carryUsd: z.number().nonnegative().nullable(),
  /** A tool: called at least once. The skill list: some skill was used. Null for other parts. */
  used: z.boolean().nullable(),
});
export type ReportContextPart = z.infer<typeof ReportContextPartSchema>;

/** What a session carried from its first request on, and what of it went unused (1.35.0). */
export const ReportContextSchema = z.object({
  /** Exact: everything the first request read. */
  tokens: z.int().nonnegative(),
  /** In cache order: tools, system prompt, then messages. */
  parts: z.array(ReportContextPartSchema),
  /** Start and carry cost of the parts whose `used` is false. */
  unusedUsd: z.number().nonnegative().nullable(),
  skillsListed: z.array(z.string()),
  skillsUsed: z.array(z.string()),
});
export type ReportContext = z.infer<typeof ReportContextSchema>;

export const ReportRunSchema = z.object({
  runId: RunIdSchema,
  taskId: TaskIdSchema.nullable(),
  role: RoleSchema,
  model: z.string(),
  state: RunStateSchema,
  createdAt: TimestampSchema,
  startedAt: TimestampSchema.nullable(),
  endedAt: TimestampSchema.nullable(),
  /** `transcript`: the agent's own session log was read; `events`: only Captain's records were. */
  source: z.enum(['transcript', 'events']),
  totals: ReportTotalsSchema,
  segments: z.array(ReportSegmentSchema),
  /** Segments merged away by `maxSegmentsPerRun`. */
  segmentsMerged: z.int().nonnegative(),
  /** Null when the run made no model call that the report could read. */
  startup: ReportStartupSchema.nullable().optional(),
  rewarm: ReportRewarmSchema.nullable().optional(),
  /** Null when the session log does not record its first request. */
  context: ReportContextSchema.nullable().optional(),
});
export type ReportRun = z.infer<typeof ReportRunSchema>;

export const ReportTaskSchema = z.object({
  id: TaskIdSchema,
  parentId: TaskIdSchema.nullable(),
  /** 0 for the task asked about. */
  depth: z.int().nonnegative(),
  title: z.string(),
  intent: TaskIntentSchema,
  start: TimestampSchema.nullable(),
  end: TimestampSchema.nullable(),
  /** This task's own runs. */
  own: ReportTotalsSchema,
  /** This task and every descendant. */
  subtree: ReportTotalsSchema,
  runIds: z.array(RunIdSchema),
});
export type ReportTask = z.infer<typeof ReportTaskSchema>;

export const ReportHintSchema = z.object({
  /** Stable rule name, e.g. `repeated_command`. */
  rule: z.string(),
  severity: z.enum(['info', 'warn']),
  message: z.string(),
  taskId: TaskIdSchema.nullable(),
  runId: RunIdSchema.nullable(),
  /** What following the hint could save, when the rule can tell. */
  savingMs: z.int().nonnegative().nullable(),
  savingUsd: z.number().nonnegative().nullable(),
});
export type ReportHint = z.infer<typeof ReportHintSchema>;

/** Runs of one role across the tree, plan checks apart (1.34.0). */
export const ReportRoleSchema = z.object({
  role: RoleSchema,
  /** Plan-check runs: a leader-role run that read the plan before any work. */
  planCheck: z.boolean(),
  runs: z.int().nonnegative(),
  tokens: ReportTokensSchema,
  costUsd: z.number().nonnegative(),
  costIsEstimate: z.boolean(),
  startupUsd: z.number().nonnegative(),
  rewarmUsd: z.number().nonnegative(),
});
export type ReportRole = z.infer<typeof ReportRoleSchema>;

export const TaskReportSchema = z.object({
  rootId: TaskIdSchema,
  generatedAt: TimestampSchema,
  /** Depth first, each task before its children: the tree in reading order. */
  tasks: z.array(ReportTaskSchema),
  runs: z.array(ReportRunSchema),
  hints: z.array(ReportHintSchema),
  /** The tree's plan checks: planning, kept out of `tasks` and `runs` (1.34.0). */
  planning: ReportTotalsSchema.nullable().optional(),
  /** Cost by role, plan checks included, largest first (1.34.0). */
  byRole: z.array(ReportRoleSchema).optional(),
});
export type TaskReport = z.infer<typeof TaskReportSchema>;
