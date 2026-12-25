import { z } from 'zod';

/** Role of an agent run. */
export const RoleSchema = z.enum(['captain', 'leader', 'worker', 'verifier']);
export type Role = z.infer<typeof RoleSchema>;

/**
 * What a run is for, when its role alone does not say: a plan check (#109) runs as a `verifier`,
 * the same read-only reviewer, but judges a split, not finished work (#194).
 */
export const RunPurposeSchema = z.enum(['plan_check']);
export type RunPurpose = z.infer<typeof RunPurposeSchema>;

/** Who is calling: a run's role, the human, an outside session, or the daemon itself. */
export const ActorKindSchema = z.enum([
  'user',
  'captain',
  'leader',
  'worker',
  'verifier',
  'external',
  'system',
]);
export type ActorKind = z.infer<typeof ActorKindSchema>;

/** §6.1. Transitions live in transitions.ts. */
export const RunStateSchema = z.enum([
  'queued',
  'starting',
  'working',
  'idle',
  'waiting_permission',
  'errored',
  'stuck',
  'exited',
  'killed',
  'interrupted',
]);
export type RunState = z.infer<typeof RunStateSchema>;

export const ConfidenceSchema = z.enum(['certain', 'guessed']);
export type Confidence = z.infer<typeof ConfidenceSchema>;

export const TaskPhaseSchema = z.enum(['draft', 'approved']);
export type TaskPhase = z.infer<typeof TaskPhaseSchema>;

/** Only what a person or agent wrote. Display state is derived (§5.2), never stored. */
export const TaskIntentSchema = z.enum(['todo', 'blocked', 'verify', 'done', 'cancelled']);
export type TaskIntent = z.infer<typeof TaskIntentSchema>;

/** Derived by core for display. Nobody writes it. */
export const DisplayStateSchema = z.enum([
  'draft',
  'todo',
  'ready',
  'running',
  'failed',
  'blocked',
  'verify',
  'done',
  'cancelled',
  'archived',
]);
export type DisplayState = z.infer<typeof DisplayStateSchema>;

export const SizeSchema = z.enum(['S', 'M', 'L']);
export type Size = z.infer<typeof SizeSchema>;

/**
 * Which finished tasks a verifier checks (1.78.0). Absent and `key`: the main task, a task with a PR
 * of its own, and those marked `own`; the rest pass on the tests Quoll itself saw pass.
 */
export const TaskVerifySchema = z.enum([
  /** Also against a repository whose default is every task. */
  'key',
  /** This task gets a check of its own: a mistake in it is dear. */
  'own',
  /** This task and everything below it. */
  'all',
]);
export type TaskVerify = z.infer<typeof TaskVerifySchema>;

export const AskKindSchema = z.enum([
  'question',
  'verify_fail',
  'stuck',
  'plan_review',
  'permission',
  'interrupted',
  /** Something a polled source saw (a PR comment, CI failing) that the user should look at (§14.4). */
  'event',
]);
export type AskKind = z.infer<typeof AskKindSchema>;

export const AskStateSchema = z.enum(['open', 'answered', 'dismissed']);
export type AskState = z.infer<typeof AskStateSchema>;

export const VerdictResultSchema = z.enum(['pass', 'partial', 'fail']);
export type VerdictResult = z.infer<typeof VerdictResultSchema>;

/** Where a message to an agent came from (captain_messages.origin, §11). */
export const OriginSchema = z.enum(['user', 'agent', 'system', 'captain_say']);
export type Origin = z.infer<typeof OriginSchema>;
