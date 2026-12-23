import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import {
  AskIdSchema,
  RunIdSchema,
  SourceIdSchema,
  SubscriptionIdSchema,
  TaskIdSchema,
} from '../ids.ts';

/**
 * External event sources (§14). A source is polled for a full snapshot; the generic layer compares
 * it with the last one and turns differences into typed changes. v1 kinds: github-pr.
 */
export const SourceKindNameSchema = z.enum(['github-pr']);
export type SourceKindName = z.infer<typeof SourceKindNameSchema>;

/** Human handle for a source, e.g. `gh-mine`; ids stay `s_…`. */
export const SourceNameSchema = z
  .string()
  .regex(/^[a-z][a-z0-9-]{1,39}$/, 'lowercase letters, digits and dashes, 2–40 chars');

export const SourceStateSchema = z.enum(['ok', 'error', 'backoff']);

export const SourceSchema = z.object({
  id: SourceIdSchema,
  name: SourceNameSchema,
  kind: SourceKindNameSchema,
  /** Kind-specific configuration, validated by the kind. Secrets only as `{{secret:name}}`. */
  config: z.record(z.string(), z.unknown()),
  /** Generic comparison: fields to watch. Kinds with their own diff ignore it. */
  watch: z.array(z.string()).nullable(),
  intervalSec: z.int().min(60),
  enabled: z.boolean(),
  state: SourceStateSchema,
  lastError: z.string().nullable(),
  lastPolledAt: TimestampSchema.nullable(),
  createdAt: TimestampSchema,
});
export type Source = z.infer<typeof SourceSchema>;

/** A typed change one poll found (§14.2). `data` follows the kind's schema for `kind`. */
export const ChangeSchema = z.object({
  kind: z.string().min(1),
  /** Dedupe key: the same observation is delivered once, ever (e.g. `ci_failed@<sha>`). */
  observationKey: z.string().min(1),
  /** One line built from a template; never carries external free text unfenced (§22.4). */
  summary: z.string(),
  data: z.record(z.string(), z.unknown()),
});
export type Change = z.infer<typeof ChangeSchema>;

/** One leaf test on a dotted path into the event (`kind`, `data.repo`…). */
export const MatchTestSchema = z.union([
  z.object({ eq: z.union([z.string(), z.number(), z.boolean(), z.null()]) }).strict(),
  z.object({ in: z.array(z.union([z.string(), z.number(), z.boolean()])).min(1) }).strict(),
  z.object({ glob: z.string().min(1) }).strict(),
  z.object({ exists: z.boolean() }).strict(),
]);
export type MatchTest = z.infer<typeof MatchTestSchema>;

/**
 * Structured predicate (§14.4): every key is a path that must pass its test; `all`/`any` combine
 * nested predicates. No expressions, no scripts.
 */
export type Match = { all?: Match[]; any?: Match[] } & Record<
  string,
  MatchTest | Match[] | undefined
>;
export const MatchSchema: z.ZodType<Match> = z.lazy(() =>
  z.record(z.string(), z.union([MatchTestSchema, z.array(MatchSchema)])).superRefine((m, ctx) => {
    for (const [k, v] of Object.entries(m)) {
      const combinator = k === 'all' || k === 'any';
      if (combinator !== Array.isArray(v)) {
        ctx.addIssue({
          code: 'custom',
          message: combinator ? `${k} takes a list of predicates` : `${k} takes a test`,
          path: [k],
        });
      }
    }
  }),
);

/**
 * What a matching event does, executed by code (§14.4). v1 (M2): ask_user, notify, wake_run,
 * wake_leader. set_task, spawn_run and notify_captain come with M3's task subscriptions.
 */
export const WatchActionSchema = z.discriminatedUnion('do', [
  z.object({ do: z.literal('ask_user') }),
  /** A line on the task's history (its card shows it), nothing else. */
  z.object({ do: z.literal('notify') }),
  /** Handle it: the given run, else the task's current live run. */
  z.object({ do: z.literal('wake_run'), runId: RunIdSchema.optional() }),
  /** Told for information (or to handle, when no run can): the nearest live leader. */
  z.object({ do: z.literal('wake_leader') }),
]);
export type WatchAction = z.infer<typeof WatchActionSchema>;

export const WatchActionKindSchema = z.enum(['ask_user', 'notify', 'wake_run', 'wake_leader']);
export type WatchActionKind = z.infer<typeof WatchActionKindSchema>;

export const WatchSchema = z.object({
  id: SubscriptionIdSchema,
  /** null = global (e.g. "my PRs" → Needs you). */
  taskId: TaskIdSchema.nullable(),
  /** null = any source. */
  sourceId: SourceIdSchema.nullable(),
  match: MatchSchema,
  actions: z.array(WatchActionSchema).min(1),
  createdBy: ActorSchema,
  /** 'task_closed' ends it with the task; 'forever'; or an ISO time. */
  until: z.union([z.enum(['task_closed', 'forever']), TimestampSchema]),
  paused: z.boolean(),
  createdAt: TimestampSchema,
});
export type Watch = z.infer<typeof WatchSchema>;

/**
 * A PR's state as the github-pr source last saw it (`source.pr`). Only GitHub's enum-like fields:
 * no title, body or comments, so a caller can show it without fencing external text (§14.6).
 */
export const PrStatusSchema = z.object({
  state: z.enum(['OPEN', 'MERGED', 'CLOSED']),
  draft: z.boolean(),
  /** statusCheckRollup of the head commit: SUCCESS, FAILURE, PENDING…; null when it has no checks. */
  checks: z.string().nullable(),
  /** reviewDecision: APPROVED, CHANGES_REQUESTED, REVIEW_REQUIRED; null when none is needed. */
  review: z.string().nullable(),
  /** MERGEABLE, CONFLICTING or UNKNOWN. */
  mergeable: z.string(),
  headSha: z.string(),
});
export type PrStatus = z.infer<typeof PrStatusSchema>;

/** What a PR needs someone for. `approved` needs only the merge. */
export const PrNeedSchema = z.enum(['ci', 'conflict', 'review', 'comment', 'approved']);

/**
 * What Captain is doing about a PR (`task.prs`):
 * `working`: the run told about `about` is in a turn; `told`: it was told and is not;
 * `you`: there is an open card about it; `nobody`: it needs something and no one is on it;
 * `watching`: nothing to do, and a source follows it; `none`: it has ended, or no source follows it.
 */
export const PrDoingSchema = z.object({
  state: z.enum(['none', 'watching', 'told', 'working', 'you', 'nobody']),
  about: PrNeedSchema.nullable(),
  runId: RunIdSchema.nullable(),
  askId: AskIdSchema.nullable(),
});

/** A PR of a task or of one under it. */
export const TaskPrSchema = z.object({
  taskId: TaskIdSchema,
  url: z.string(),
  /** `owner/repo#12`; null when it is not on GitHub. */
  key: z.string().nullable(),
  /** Untrusted: written on GitHub. null while no source has seen the PR. */
  title: z.string().nullable(),
  status: PrStatusSchema.nullable(),
  polledAt: TimestampSchema.nullable(),
  /** `error`/`backoff`: polls are failing and the rest is as of `polledAt`. */
  sourceState: SourceStateSchema.nullable(),
  sourceError: z.string().nullable(),
  doing: PrDoingSchema,
});

/** Finished work that got no PR, while the card about it is open. */
export const FailedPrSchema = z.object({
  taskId: TaskIdSchema,
  askId: AskIdSchema,
  /** `push`: the branch did not reach origin; `open`: it did, but gh opened no PR. */
  step: z.enum(['push', 'open']),
  branch: z.string(),
  /** What git or gh said. */
  reason: z.string(),
});
