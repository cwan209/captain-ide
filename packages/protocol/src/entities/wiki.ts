import { z } from 'zod';
import { ActorSchema, TimestampSchema } from '../common.ts';
import { ArtifactIdSchema, TaskIdSchema, WikiIdSchema } from '../ids.ts';

/** What a wiki page is (§5.6). `decision` pages come only from the user (§22.7). */
export const WikiKindSchema = z.enum([
  'spec',
  'plan',
  'decision',
  'evidence',
  'research',
  'digest',
  'design',
]);
export type WikiKind = z.infer<typeof WikiKindSchema>;

/** A superseded page stays readable and searchable, greyed out, pointing at what replaced it. */
export const WikiStateSchema = z.enum(['current', 'superseded']);
export type WikiState = z.infer<typeof WikiStateSchema>;

/** Since 1.22 (§5.6). */
export const WikiPageSchema = z.object({
  id: WikiIdSchema,
  /** Unique, readable handle; `wiki.show` accepts it in place of the id. */
  slug: z.string(),
  title: z.string(),
  kind: WikiKindSchema,
  author: ActorSchema,
  labels: z.array(z.string()),
  /** Markdown. */
  body: z.string(),
  state: WikiStateSchema,
  supersededBy: WikiIdSchema.nullable(),
  supersededReason: z.string().nullable(),
  /** Starts at 1; `wiki.edit` must name the version it read (CAS, like plans). */
  version: z.int().positive(),
  createdAt: TimestampSchema,
  updatedAt: TimestampSchema,
});
export type WikiPage = z.infer<typeof WikiPageSchema>;

/** A page in a list: everything but the body. */
export const WikiSummarySchema = WikiPageSchema.omit({ body: true });
export type WikiSummary = z.infer<typeof WikiSummarySchema>;

/** What a link joins: tasks, wiki pages and artifacts, any two of them (§5.6 `links`). */
export const LinkKindSchema = z.enum(['task', 'wiki', 'artifact']);
export type LinkKind = z.infer<typeof LinkKindSchema>;

/** `source`: the source end was made from the other. `uses`: it refers to it. */
export const LinkRoleSchema = z.enum(['source', 'uses', 'supersedes']);
export type LinkRole = z.infer<typeof LinkRoleSchema>;

export const LinkSchema = z.object({
  srcKind: LinkKindSchema,
  srcId: z.string(),
  dstKind: LinkKindSchema,
  dstId: z.string(),
  role: LinkRoleSchema,
  /** The title of the task end (either side) when the link was made, shown once it is deleted. */
  taskTitle: z.string().nullable(),
  createdAt: TimestampSchema,
});
export type Link = z.infer<typeof LinkSchema>;

/** One link seen from a page: the other end, which way it points, and what that end is now. */
export const LinkViewSchema = z.object({
  /** `out`: this page → the other end; `in`: the other end → this page. */
  direction: z.enum(['out', 'in']),
  role: LinkRoleSchema,
  kind: LinkKindSchema,
  id: z.string(),
  title: z.string().nullable(),
  /** The task's status or the page's state; null when the other end is gone. */
  state: z.string().nullable(),
  /** The task was deleted: shown as "deleted task t_… (title)". */
  deleted: z.boolean(),
});
export type LinkView = z.infer<typeof LinkViewSchema>;

/** What a task produced or uses: a PR, a plan, a report, a wiki page, evidence (§5.6, design §1). */
export const ArtifactKindSchema = z.enum(['pr', 'plan', 'report', 'wiki', 'evidence']);
export type ArtifactKind = z.infer<typeof ArtifactKindSchema>;

export const ArtifactStateSchema = z.enum(['draft', 'final']);
export type ArtifactState = z.infer<typeof ArtifactStateSchema>;

/** Since 1.22. */
export const ArtifactSchema = z.object({
  id: ArtifactIdSchema,
  kind: ArtifactKindSchema,
  /** A URL, a path, or a wiki page id for kind `wiki`. */
  ref: z.string(),
  title: z.string().nullable(),
  state: ArtifactStateSchema,
  /** The task it came from. */
  taskId: TaskIdSchema,
  createdBy: ActorSchema,
  createdAt: TimestampSchema,
});
export type Artifact = z.infer<typeof ArtifactSchema>;
