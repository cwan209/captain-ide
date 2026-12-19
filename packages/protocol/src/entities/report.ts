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

export const TaskReportSchema = z.object({
  rootId: TaskIdSchema,
  generatedAt: TimestampSchema,
  /** Depth first, each task before its children: the tree in reading order. */
  tasks: z.array(ReportTaskSchema),
  runs: z.array(ReportRunSchema),
  hints: z.array(ReportHintSchema),
});
export type TaskReport = z.infer<typeof TaskReportSchema>;
