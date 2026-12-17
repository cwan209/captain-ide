import type { Change } from '@captain/protocol';
import { z } from 'zod';
import type { PolledItem, PollContext, SourceKind } from '../types.ts';

/**
 * github-pr (§14.2): one GraphQL query for the person's open PRs plus any PR the config names or
 * the source already follows, through the person's own `gh` login. Changes are domain events
 * (`pr.ci_failed`, `pr.commented`…) keyed so each is reported once per head sha or comment.
 */

const RefSchema = z.string().regex(/^[\w.-]+\/[\w.-]+#\d+$/, 'expected owner/repo#number');

export const GithubPrConfigSchema = z.object({
  /** Follow every open PR the gh user authored (the old PR Watcher's scope). */
  mine: z.boolean().default(true),
  /** More PRs to follow, as `owner/repo#12`. */
  prs: z.array(RefSchema).default([]),
  /** Logins trusted besides the gh user and OWNER/MEMBER/COLLABORATOR (§22.4), e.g. bots. */
  trustedLogins: z.array(z.string()).default([]),
});
export type GithubPrConfig = z.infer<typeof GithubPrConfigSchema>;

const TRUSTED_ASSOCIATIONS = new Set(['OWNER', 'MEMBER', 'COLLABORATOR']);

export interface PrComment {
  id: string;
  kind: 'comment' | 'review';
  author: string;
  association: string;
  trusted: boolean;
  url: string;
  body: string;
  /** Reviews only: APPROVED, CHANGES_REQUESTED, COMMENTED… */
  state?: string;
}

export interface PrItem {
  repo: string;
  number: number;
  url: string;
  /** Untrusted (written by the PR author); never put in a summary. */
  title: string;
  author: string;
  /** The gh login that polled: comments by it are the person's (or their agents') own. */
  viewer: string;
  state: 'OPEN' | 'MERGED' | 'CLOSED';
  draft: boolean;
  headRef: string;
  headSha: string;
  mergeable: string;
  reviewDecision: string | null;
  checks: string | null;
  comments: PrComment[];
}

const Login = z.object({ login: z.string() }).nullable().catch(null);
const CommentNode = z.object({
  databaseId: z.number().nullable().catch(null),
  url: z.string().catch(''),
  body: z.string().catch(''),
  authorAssociation: z.string().catch('NONE'),
  author: Login,
  state: z.string().optional(),
});
const PrNode = z.object({
  number: z.number(),
  url: z.string(),
  title: z.string().catch(''),
  state: z.enum(['OPEN', 'MERGED', 'CLOSED']),
  isDraft: z.boolean().catch(false),
  headRefName: z.string().catch(''),
  headRefOid: z.string().catch(''),
  mergeable: z.string().catch('UNKNOWN'),
  reviewDecision: z.string().nullable().catch(null),
  author: Login,
  repository: z.object({ nameWithOwner: z.string() }),
  commits: z
    .object({
      nodes: z.array(
        z.object({
          commit: z.object({
            statusCheckRollup: z.object({ state: z.string() }).nullable().catch(null),
          }),
        }),
      ),
    })
    .catch({ nodes: [] }),
  comments: z.object({ nodes: z.array(CommentNode) }).catch({ nodes: [] }),
  reviews: z.object({ nodes: z.array(CommentNode) }).catch({ nodes: [] }),
});
type PrNodeT = z.infer<typeof PrNode>;

const PR_FIELDS = `
  number url title state isDraft headRefName headRefOid mergeable reviewDecision
  author { login }
  repository { nameWithOwner }
  commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }
  comments(last: 20) { nodes { databaseId url body authorAssociation author { login } } }
  reviews(last: 20) { nodes { databaseId url body state authorAssociation author { login } } }`;

/** Exported for tests and the fake gh: the exact query shape the source sends. */
export function buildQuery(refs: readonly string[], mine: boolean): string {
  const parts = [
    `viewer { login${mine ? ` pullRequests(states: OPEN, first: 50, orderBy: {field: UPDATED_AT, direction: DESC}) { nodes { ...PR } }` : ''} }`,
  ];
  refs.forEach((ref, i) => {
    const m = /^([\w.-]+)\/([\w.-]+)#(\d+)$/.exec(ref);
    if (m === null) return;
    parts.push(
      `p${i}: repository(owner: ${JSON.stringify(m[1])}, name: ${JSON.stringify(m[2])}) { pullRequest(number: ${m[3]}) { ...PR } }`,
    );
  });
  return `query { ${parts.join(' ')} }\nfragment PR on PullRequest {${PR_FIELDS} }`;
}

const ResponseSchema = z.object({
  data: z
    .object({
      viewer: z.object({
        login: z.string(),
        pullRequests: z.object({ nodes: z.array(z.unknown()) }).optional(),
      }),
    })
    .catchall(z.object({ pullRequest: z.unknown().nullable() }).nullable()),
  errors: z.array(z.object({ message: z.string() })).optional(),
});

function toItem(node: PrNodeT, viewer: string, trustedLogins: ReadonlySet<string>): PrItem {
  const trusted = (login: string, assoc: string) =>
    login === viewer || TRUSTED_ASSOCIATIONS.has(assoc) || trustedLogins.has(login);
  const comments: PrComment[] = [];
  for (const c of node.comments.nodes) {
    if (c.databaseId === null) continue;
    const author = c.author?.login ?? 'ghost';
    comments.push({
      id: String(c.databaseId),
      kind: 'comment',
      author,
      association: c.authorAssociation,
      trusted: trusted(author, c.authorAssociation),
      url: c.url,
      body: c.body,
    });
  }
  for (const r of node.reviews.nodes) {
    if (r.databaseId === null) continue;
    const author = r.author?.login ?? 'ghost';
    comments.push({
      id: String(r.databaseId),
      kind: 'review',
      author,
      association: r.authorAssociation,
      trusted: trusted(author, r.authorAssociation),
      url: r.url,
      body: r.body,
      ...(r.state === undefined ? {} : { state: r.state }),
    });
  }
  return {
    repo: node.repository.nameWithOwner,
    number: node.number,
    url: node.url,
    title: node.title,
    author: node.author?.login ?? 'ghost',
    viewer,
    state: node.state,
    draft: node.isDraft,
    headRef: node.headRefName,
    headSha: node.headRefOid,
    mergeable: node.mergeable,
    reviewDecision: node.reviewDecision,
    checks: node.commits.nodes[0]?.commit.statusCheckRollup?.state ?? null,
    comments,
  };
}

const keyOf = (i: Pick<PrItem, 'repo' | 'number'>) => `${i.repo}#${i.number}`;
const short = (sha: string) => sha.slice(0, 7);

const PrRef = { repo: z.string(), number: z.number(), url: z.string(), trusted: z.boolean() };

export const githubPr: SourceKind<GithubPrConfig, PrItem> = {
  kind: 'github-pr',
  config: GithubPrConfigSchema,

  async poll(cfg, ctx: PollContext): Promise<PolledItem<PrItem>[]> {
    // Keep following PRs we saw open: a merged PR drops out of "my open PRs" but must report it.
    const followed = ctx.knownKeys.filter((k) => {
      const prev = ctx.previous(k) as Partial<PrItem> | undefined;
      return prev?.state === 'OPEN';
    });
    const refs = [...new Set([...cfg.prs, ...followed])];
    const query = buildQuery(refs, cfg.mine);
    const res = await ctx.gh(['api', 'graphql', '--input', '-'], JSON.stringify({ query }));
    if (res.code !== 0) {
      throw new Error(`gh api graphql failed (${res.code}): ${res.stderr.trim().slice(0, 300)}`);
    }
    const parsed = ResponseSchema.safeParse(JSON.parse(res.stdout));
    if (!parsed.success) throw new Error('unexpected GraphQL response shape');
    const { data, errors } = parsed.data;
    if (errors !== undefined && errors.length > 0 && Object.keys(data).length <= 1) {
      throw new Error(
        `GraphQL: ${errors
          .map((e) => e.message)
          .join('; ')
          .slice(0, 300)}`,
      );
    }
    const viewer = data.viewer.login;
    const trustedLogins = new Set(cfg.trustedLogins);
    const nodes: unknown[] = [...(data.viewer.pullRequests?.nodes ?? [])];
    for (const [k, v] of Object.entries(data)) {
      if (k !== 'viewer' && v !== null && typeof v === 'object' && 'pullRequest' in v) {
        nodes.push(v.pullRequest);
      }
    }
    const out = new Map<string, PolledItem<PrItem>>();
    for (const n of nodes) {
      const node = PrNode.safeParse(n);
      if (!node.success) continue;
      const item = toItem(node.data, viewer, trustedLogins);
      out.set(keyOf(item), { key: keyOf(item), item });
    }
    return [...out.values()];
  },

  diff(prev, next): Change[] {
    const ref = { repo: next.repo, number: next.number, url: next.url };
    const at = `${next.repo}#${next.number}`;
    const changes: Change[] = [];
    const add = (kind: string, observationKey: string, summary: string, extra = {}) => {
      changes.push({
        kind,
        observationKey,
        summary: `PR ${at}: ${summary}`,
        // headRef lets a `captain/<task>` branch's PR attach to its task (#105).
        data: { ...ref, sha: next.headSha, headRef: next.headRef, trusted: true, ...extra },
      });
    };
    if (prev === undefined && next.state === 'OPEN') add('pr.opened', 'opened', 'opened');
    if (next.checks === 'FAILURE' || next.checks === 'ERROR') {
      add('pr.ci_failed', `ci_failed@${next.headSha}`, `CI failed on ${short(next.headSha)}`);
    } else if (next.checks === 'SUCCESS') {
      add('pr.ci_passed', `ci_passed@${next.headSha}`, `CI passed on ${short(next.headSha)}`);
    }
    if (next.mergeable === 'CONFLICTING') {
      add('pr.conflict', `conflict@${next.headSha}`, `conflicts with its base`);
    }
    const reviews = next.comments.filter((c) => c.kind === 'review');
    if (next.reviewDecision === 'CHANGES_REQUESTED') {
      const last = reviews.filter((r) => r.state === 'CHANGES_REQUESTED').at(-1);
      add(
        'pr.changes_requested',
        `changes_requested@${last?.id ?? next.headSha}`,
        `changes requested${last === undefined ? '' : ` by @${last.author}`}`,
        { trusted: last?.trusted ?? true, author: last?.author ?? null },
      );
    } else if (next.reviewDecision === 'APPROVED') {
      // Keyed by the approving review, so a later push doesn't announce the same approval again.
      const last = reviews.filter((r) => r.state === 'APPROVED').at(-1);
      add(
        'pr.approved',
        `approved@${last?.id ?? next.headSha}`,
        `approved${last === undefined ? '' : ` by @${last.author}`}`,
      );
    }
    for (const c of next.comments) {
      // A review with no text is a verdict, covered by reviewDecision above.
      if (c.kind === 'review' && c.body.trim() === '') continue;
      add('pr.commented', `${c.kind}@${c.id}`, `new ${c.kind} by @${c.author}`, {
        trusted: c.trusted,
        author: c.author,
        association: c.association,
        commentId: c.id,
        commentUrl: c.url,
        self: c.author === next.viewer,
      });
    }
    if (next.state === 'MERGED') add('pr.merged', 'merged', 'merged');
    if (next.state === 'CLOSED') add('pr.closed', 'closed', 'closed without merging');
    return changes;
  },

  changeKinds: {
    'pr.opened': z.object(PrRef),
    'pr.ci_failed': z.object({ ...PrRef, sha: z.string() }),
    'pr.ci_passed': z.object({ ...PrRef, sha: z.string() }),
    'pr.conflict': z.object({ ...PrRef, sha: z.string() }),
    'pr.changes_requested': z.object({ ...PrRef, author: z.string().nullable() }),
    'pr.approved': z.object(PrRef),
    'pr.commented': z.object({
      ...PrRef,
      author: z.string(),
      association: z.string(),
      commentId: z.string(),
      commentUrl: z.string(),
      self: z.boolean(),
    }),
    'pr.merged': z.object(PrRef),
    'pr.closed': z.object(PrRef),
  },
};
