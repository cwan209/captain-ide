import { z } from 'zod';
import { ActorSchema, TimestampSchema } from './common.ts';

/**
 * Internal events (§5.1): appended in the same transaction as the state change. Clients use them
 * for history and incremental updates (resume from the last seen seq). Naming: `noun.past_tense`.
 *
 * v0 keeps payloads loosely typed; update events carry `{ before, after }` field diffs.
 */
export const EVENT_TYPES = [
  'task.created',
  'task.updated',
  'task.moved',
  'task.deps_changed',
  'task.logged',
  'task.archived',
  'task.unarchived',
  'task.deleted', // tombstone (§5.9)
  /** A verification of the task's work finished (entity task, payload { verdict }). */
  'task.verdict_recorded',
  /**
   * Commits found on (or dropped from) a task's branch, since 1.27 (entity task, payload { added },
   * negative when dropped). Clients showing the task's commits refetch on it.
   */
  'task.commits_changed',
  /**
   * One plan option was picked (entity: the planned task; payload { picked, kept, dropped }). The
   * moves and archives it caused have their own events; this one says why they happened.
   */
  'plan.picked',
  /** A task's plan prose was written (entity task, payload { plan }). */
  'plan.prose_set',
  /**
   * Comment threads (§5.5), entity: the thread's task, so `task` subscribers see them. Payload
   * { threadId, thread, comment } for added, { threadId, comment } for replied, { threadId, state,
   * updatedAt } for resolved and reopened. A split or merge that carries an open thread to another
   * task is a reopened one with its { thread }, entity: the task it is on now. Deleting the task keeps them (its threads stay, orphaned).
   */
  'comment.added',
  'comment.replied',
  'comment.resolved',
  'comment.reopened',
  'run.created',
  'run.started',
  'run.state_changed',
  'run.updated', // fields other than state and usage: takenOver, sessionRef, diffStat
  'run.usage',
  'run.ended',
  /** Another `Run.activity`, since 1.59. Payload { activity }, null when it is no longer known. */
  'run.activity_changed',
  'ask.created',
  'ask.answered',
  'ask.dismissed',
  'ask.routed',
  'captain.message_added',
  'captain.checkpointed',
  'source.added',
  'source.updated',
  'source.removed',
  /** One new change a poll found (§14.3); actor is `source:<id>`. */
  'source.observed',
  'subscription.added',
  'subscription.removed',
  /** A subscription matched a change and its actions ran (or were held for coalescing). */
  'subscription.fired',
  'daemon.started',
  /**
   * Model trials (§21), since 1.19. Entity: the trial's task, so `task` subscribers see them; payload
   * { trialId, row, variants } (the trial's whole state, so a replay rebuilds it) plus { variant,
   * outcome } for variant_ended and updated, { variant, reason } for picked. `updated`: a variant got
   * its run or new numbers without ending.
   */
  'trial.started',
  'trial.updated',
  'trial.variant_ended',
  'trial.done',
  'trial.stopped',
  'trial.picked',
  /**
   * The shared browser (§20), since 1.21. Entity: the tree's top-level task. Payload { tabId, url, … }:
   * opened/closed a tab, acted (action: click | type | goto | back | reload, never the typed text),
   * control_changed { control }, hosts_changed { allowHosts }.
   */
  'browser.opened',
  'browser.acted',
  'browser.closed',
  'browser.control_changed',
  'browser.hosts_changed',
  /**
   * The wiki (§5.6), since 1.22. Entity `wiki`, the page. Payload { page } (the whole row, so a
   * replay rebuilds it); linked/unlinked carry { link } instead.
   */
  'wiki.created',
  'wiki.edited',
  'wiki.superseded',
  'wiki.linked',
  'wiki.unlinked',
  /** Artifacts (§5.6), since 1.22. Entity: the artifact's task. Payload { artifact }. */
  'artifact.added',
  'artifact.updated',
  /**
   * Lessons, since 1.56. Entity `lesson`. Payload { lesson }, the whole row; dropped has none, and
   * takes the lesson's earlier events with it.
   */
  'lesson.proposed',
  'lesson.kept',
  /** By the weekly tidy-up, since 1.70. */
  'lesson.removed',
  'lesson.dropped',
] as const;

export const EventTypeSchema = z.enum(EVENT_TYPES);
export type EventType = z.infer<typeof EventTypeSchema>;

export const EntityKindSchema = z.enum([
  'task',
  'run',
  'ask',
  'captain',
  'daemon',
  'source',
  'subscription',
  /** Since 1.22. Not a subscription topic: follow the wiki with an untopiced events.tail. */
  'wiki',
  /** Since 1.56. Not a subscription topic either. */
  'lesson',
]);
export type EntityKind = z.infer<typeof EntityKindSchema>;

export const EventSchema = z.object({
  seq: z.int().positive(),
  ts: TimestampSchema,
  actor: ActorSchema,
  type: EventTypeSchema,
  entity: EntityKindSchema,
  entityId: z.string(),
  payload: z.record(z.string(), z.unknown()),
  /** Events from one command share it, so the command can be undone as a unit. */
  cmdId: z.string().nullable(),
});
export type Event = z.infer<typeof EventSchema>;

/** Subscription topic: a whole entity kind (`run`) or one entity (`run:r_…`). */
export const TopicSchema = z
  .string()
  .regex(
    /^(task|run|ask|captain|daemon|source|subscription)(:[a-z]{1,2}_[0-9a-f]{32})?$/,
    'expected <entity> or <entity>:<id>',
  );
export type Topic = z.infer<typeof TopicSchema>;
