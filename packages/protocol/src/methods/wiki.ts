import { z } from 'zod';
import {
  LinkRoleSchema,
  LinkSchema,
  LinkViewSchema,
  WikiKindSchema,
  WikiPageSchema,
  WikiStateSchema,
  WikiSummarySchema,
} from '../entities/wiki.ts';
import { IdRefSchema } from '../ids.ts';
import { READ_ANY, type PermRule } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/**
 * Every agent may write the wiki: that is how knowledge outlives a run. The daemon adds two rules
 * the table can't say (§22.7): only the user writes `decision` pages, and an agent may not change a
 * page the user wrote.
 */
const WIKI_WRITE: PermRule = {
  user: 'any',
  captain: 'any',
  leader: 'any',
  worker: 'any',
  verifier: 'any',
};

/** A page id, a unique short id, or the page's slug. */
const PageRefSchema = z.string().min(1).max(200);
const LabelsSchema = z.array(z.string().min(1).max(40)).max(20);

/** The wiki (§5.6), since 1.22. */
export const wikiMethods = defineMethods('wiki', {
  list: method({
    summary: 'Wiki pages, newest change first. Superseded pages are listed too, marked.',
    params: z.object({
      kind: WikiKindSchema.optional(),
      state: WikiStateSchema.optional(),
      label: z.string().min(1).optional(),
      /** Only pages linked to this task, either way. */
      taskId: IdRefSchema.optional(),
    }),
    result: z.object({ items: z.array(WikiSummarySchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { examples: ['capi wiki list --kind decision --json', 'capi wiki list --task-id t_9c1d'] },
  }),

  show: method({
    summary: 'One page with its links to tasks, artifacts and other pages, both ways.',
    params: z.object({ id: PageRefSchema }),
    result: z.object({ page: WikiPageSchema, links: z.array(LinkViewSchema) }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['id'], examples: ['capi wiki show w_4a1b', 'capi wiki show cache-choice'] },
  }),

  search: method({
    summary:
      'Full-text search over titles and bodies, superseded pages included (marked). Any language.',
    params: z.object({
      query: z.string().min(1).max(200),
      limit: z.int().min(1).max(50).optional(),
    }),
    result: z.object({
      items: z.array(z.object({ page: WikiSummarySchema, snippet: z.string() })),
    }),
    mutates: false,
    perm: READ_ANY,
    cli: { positional: ['query'], examples: ['capi wiki search "postgres cache"'] },
  }),

  create: method({
    summary:
      'Write a new page. With --task-id it is linked as made from that task and listed among its artifacts.',
    params: z.object({
      title: z.string().min(1).max(200),
      kind: WikiKindSchema,
      body: z.string().max(200_000),
      /** Default: made from the title. */
      slug: z.string().min(1).max(80).optional(),
      labels: LabelsSchema.optional(),
      taskId: IdRefSchema.optional(),
    }),
    result: z.object({ page: WikiPageSchema }),
    mutates: true,
    perm: WIKI_WRITE,
    cli: {
      positional: ['title'],
      fileArgs: ['body'],
      examples: [
        'capi wiki create "Cache: SQLite, not Redis" --kind design --body-file notes.md --task-id t_9c1d',
      ],
    },
  }),

  edit: method({
    summary: 'Change a page. Name the version you read; a newer one is a conflict.',
    params: z.object({
      id: PageRefSchema,
      expectVersion: z.int().positive(),
      title: z.string().min(1).max(200).optional(),
      body: z.string().max(200_000).optional(),
      kind: WikiKindSchema.optional(),
      labels: LabelsSchema.optional(),
    }),
    result: z.object({ page: WikiPageSchema }),
    mutates: true,
    perm: WIKI_WRITE,
    cli: {
      positional: ['id'],
      fileArgs: ['body'],
      examples: ['capi wiki edit w_4a1b --expect-version 3 --body-file page.md'],
    },
  }),

  supersede: method({
    summary: 'Mark a page replaced by another, and why. It stays readable and searchable.',
    params: z.object({ id: PageRefSchema, by: PageRefSchema, reason: z.string().min(1).max(500) }),
    result: z.object({ page: WikiPageSchema }),
    mutates: true,
    perm: WIKI_WRITE,
    cli: {
      positional: ['id'],
      examples: [
        'capi wiki supersede w_4a1b --by w_7c2d --reason "moved to Postgres after load test"',
      ],
    },
  }),

  link: method({
    summary:
      'Link a page to a task. `uses`: the task relies on the page (it goes into its brief). `source`: the page came from the task.',
    params: z.object({ id: PageRefSchema, taskId: IdRefSchema, role: LinkRoleSchema.optional() }),
    result: z.object({ link: LinkSchema }),
    mutates: true,
    perm: WIKI_WRITE,
    cli: { positional: ['id'], examples: ['capi wiki link w_4a1b --task-id t_9c1d --role uses'] },
  }),

  unlink: method({
    summary: 'Remove a link between a page and a task.',
    params: z.object({ id: PageRefSchema, taskId: IdRefSchema, role: LinkRoleSchema.optional() }),
    result: z.object({ removed: z.int().nonnegative() }),
    mutates: true,
    perm: WIKI_WRITE,
    cli: { positional: ['id'], examples: ['capi wiki unlink w_4a1b --task-id t_9c1d'] },
  }),
});
