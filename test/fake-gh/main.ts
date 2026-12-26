// A stand-in for `gh` (§17.2 fake GitHub): answers `gh api graphql --input -` from a JSON state file
// the test writes, in the shape GitHub's GraphQL API returns, plus `gh pr list --head` and
// `gh pr create` (a finished tree's PR, #105) for the repository FAKE_GH_REPO, and
// `gh repo create --source` (repo.create --github): a bare repository beside the state file stands
// in for GitHub. Anything else fails.
import { execFileSync } from 'node:child_process';
import { appendFileSync, mkdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { z } from 'zod';
import { CommentSchema, StateSchema, locked, writeState, type FakePrSchema } from './state.ts';

const REPO = process.env['FAKE_GH_REPO'] ?? 'acme/app';

const canPush = (c: z.infer<typeof CommentSchema>) =>
  c.canPush ?? ['OWNER', 'MEMBER', 'COLLABORATOR'].includes(c.association);

function node(pr: z.infer<typeof FakePrSchema>, viewer: string) {
  const url = `https://github.com/${pr.repo}/pull/${pr.number}`;
  const inline = (c: z.infer<typeof CommentSchema>['inline'][number]) => ({
    databaseId: c.id,
    path: c.path,
    line: c.line,
    body: c.body,
    replyTo: c.reply ? { databaseId: c.thread } : null,
  });
  const comment = (c: z.infer<typeof CommentSchema>) => ({
    databaseId: c.id,
    url: `${url}#issuecomment-${c.id}`,
    body: c.body,
    createdAt: c.at,
    authorAssociation: c.association,
    author: { login: c.author },
    ...(c.review === undefined
      ? {}
      : {
          state: c.review,
          authorCanPushToRepository: canPush(c),
          submittedAt: c.at,
          comments: { nodes: c.inline.map(inline) },
        }),
  });
  return {
    number: pr.number,
    url,
    title: pr.title ?? `PR ${pr.number}`,
    state: pr.state,
    isDraft: pr.draft,
    headRefName: pr.headRef,
    baseRefName: pr.baseRef,
    headRefOid: pr.headSha,
    mergeCommit: pr.mergeSha === null ? null : { oid: pr.mergeSha },
    mergeable: pr.mergeable,
    reviewDecision: pr.reviewDecision,
    author: { login: pr.author ?? viewer },
    repository: { nameWithOwner: pr.repo },
    commits: {
      nodes: [{ commit: { statusCheckRollup: pr.checks === null ? null : { state: pr.checks } } }],
    },
    comments: { nodes: pr.comments.filter((c) => c.review === undefined).map(comment) },
    reviews: { nodes: pr.comments.filter((c) => c.review !== undefined).map(comment) },
  };
}

/** The threads on lines of the code; an answer in one counts as a thread of its own here. */
function threads(pr: z.infer<typeof FakePrSchema>) {
  const nodes = pr.comments.flatMap((c) =>
    c.inline.map(({ path, line, body }) => ({
      isResolved: false,
      path,
      line,
      comments: {
        totalCount: 1,
        nodes: [{ author: { login: c.author }, body, createdAt: c.at ?? null }],
      },
    })),
  );
  return { totalCount: nodes.length, nodes };
}

/** GitHub understands the old name of a repository and answers with the new one. */
function answerAs(now: string): void {
  const say = process.stdout.write.bind(process.stdout);
  process.stdout.write = (text: string | Uint8Array) => say(String(text).replaceAll(REPO, now));
}

function main(): number {
  let args = process.argv.slice(2);
  const stateFile = process.env['FAKE_GH_STATE'] ?? '';
  const callsFile = process.env['FAKE_GH_CALLS'];
  if (callsFile !== undefined) appendFileSync(callsFile, `${JSON.stringify(args)}\n`);
  const state = StateSchema.parse(JSON.parse(readFileSync(stateFile, 'utf8')));
  const { renamed } = state;
  if (renamed !== undefined) {
    answerAs(renamed);
    args = args.map((a) => a.replaceAll(renamed, REPO));
  }
  if (state.viewer === '') {
    process.stderr.write('To get started with GitHub CLI, please run:  gh auth login\n');
    return 4;
  }
  if (args[0] === 'pr') return pr(args, stateFile, state);
  if (args[0] === 'repo' && args[1] === 'view') {
    process.stdout.write(
      JSON.stringify({ viewerDefaultMergeMethod: 'SQUASH', defaultBranchRef: { name: 'main' } }),
    );
    return 0;
  }
  if (args[0] === 'repo' && args[1] === 'create') return repoCreate(args, stateFile, state.viewer);
  if (args[0] === 'api' && args[2] === 'POST' && args[4] === '--input') {
    const input = readFileSync(0, 'utf8');
    // Of a daemon that was killed before it gave its words.
    if (input === '') return 1;
    const said = ['posted', args[3] ?? '', input];
    if (callsFile !== undefined) appendFileSync(callsFile, `${JSON.stringify(said)}\n`);
    return 0;
  }
  const listed = /^repos\/.+\/(?:issues|pulls)\/\d+\/comments(?=\?)/.exec(args[1] ?? '')?.[0];
  if (args[0] === 'api' && listed !== undefined) {
    const calls = callsFile === undefined ? [] : readFileSync(callsFile, 'utf8').trim().split('\n');
    const said = calls.map((l) => z.array(z.string()).parse(JSON.parse(l)));
    const there = said.filter((c) => c[0] === 'posted' && c[1]?.startsWith(listed) === true);
    process.stdout.write(`[${there.map((c) => c[2]).join(',')}]`);
    return 0;
  }
  if (args[0] === 'api' && args[2] === 'PATCH' && args[4] === '-f') return patch(args, stateFile);
  const access = /^repos\/(.+)\/collaborators\/([^/]+)\/permission$/.exec(args[1] ?? '');
  if (args[0] === 'api' && access !== null) {
    const said = state.prs
      .filter((p) => p.repo === access[1])
      .flatMap((p) => p.comments)
      .find((c) => c.author === access[2]);
    const permission = said !== undefined && canPush(said) ? 'write' : 'read';
    process.stdout.write(JSON.stringify({ permission }));
    return 0;
  }
  const commit = /^repos\/(.+)\/commits\/([^/]+)$/.exec(args[1] ?? '');
  if (args[0] === 'api' && commit !== null) {
    const of = state.prs
      .filter((p) => p.repo === commit[1])
      .flatMap((p) => [{ sha: p.headSha, at: p.headAt, parents: p.parents }, ...p.earlier])
      .find((c) => c.sha === commit[2]);
    const parents = args.at(-1)?.includes('.parents') === true ? (of?.parents ?? []) : [];
    process.stdout.write(`${[of?.at ?? '', ...parents].join(' ')}\n`);
    return of === undefined ? 1 : 0;
  }
  const compare = /^repos\/(.+)\/compare\/main\.\.\.(.+)$/.exec(args[1] ?? '');
  if (args[0] === 'api' && compare !== null) {
    const landed = state.prs.some((p) => p.mergeSha === compare[2]);
    process.stdout.write(landed ? '0\n' : '1\n');
    return 0;
  }
  const activity = /^repos\/(.+)\/activity$/.exec(args[3] ?? '');
  if (args[0] === 'api' && activity !== null) {
    const of = state.prs.filter(
      (p) => p.repo === activity[1] && args.includes(`ref=refs/heads/${p.headRef}`),
    );
    const pushed = of
      .flatMap((p) => [{ sha: p.headSha, at: p.pushedAt ?? '' }, ...p.earlier])
      .filter((c) => args.at(-1)?.includes(`"${c.sha}"`) === true);
    process.stdout.write(pushed.map((c) => `${c.at}\n`).join(''));
    return 0;
  }
  if (args[0] !== 'api' || args[1] !== 'graphql') {
    process.stderr.write(`fake gh: unsupported command: ${args.join(' ')}\n`);
    return 1;
  }
  const threadsOf = args.find((a) => a.startsWith('url='))?.slice(4);
  if (threadsOf !== undefined) {
    const of = state.prs.find((p) => `https://github.com/${p.repo}/pull/${p.number}` === threadsOf);
    process.stdout.write(
      JSON.stringify({ data: { resource: of && { reviewThreads: threads(of) } } }),
    );
    return of === undefined ? 1 : 0;
  }
  const body = z.object({ query: z.string() }).parse(JSON.parse(readFileSync(0, 'utf8')));
  const data: Record<string, unknown> = {
    viewer: {
      login: state.viewer,
      ...(body.query.includes('pullRequests(states: OPEN')
        ? {
            pullRequests: {
              nodes: state.prs
                .filter(
                  (p) =>
                    p.state === 'OPEN' &&
                    (p.author ?? state.viewer) === state.viewer &&
                    !state.gone.includes(p.repo),
                )
                .map((p) => node(p, state.viewer)),
            },
          }
        : {}),
    },
  };
  const alias =
    /(p\d+): repository\(owner: "([^"]+)", name: "([^"]+)"\) \{ pullRequest\(number: (\d+)\)/g;
  const errors: { type: string; path: string[]; message: string }[] = [];
  for (const m of body.query.matchAll(alias)) {
    const [, name = '', owner, repo, number] = m;
    const named = `${owner}/${repo}`;
    const at = named === state.renamed ? REPO : named;
    if (state.gone.includes(at)) {
      data[name] = null;
      const message = `Could not resolve to a Repository with the name '${at}'.`;
      errors.push({ type: 'NOT_FOUND', path: [name], message });
      continue;
    }
    const pr = state.prs.find((p) => p.repo === at && p.number === Number(number));
    data[name] = { pullRequest: pr === undefined ? null : node(pr, state.viewer) };
    if (pr === undefined) {
      const message = `Could not resolve to a PullRequest with the number of ${number}.`;
      errors.push({ type: 'NOT_FOUND', path: [name, 'pullRequest'], message });
    }
  }
  if (errors.length === 0) {
    process.stdout.write(JSON.stringify({ data }));
    return 0;
  }
  // What gh 2.89 does with data and errors: prints both, repeats the errors on stderr, exits 1.
  process.stdout.write(JSON.stringify({ data, errors }));
  process.stderr.write(`gh: ${errors.map((e) => e.message).join('\n')}\n`);
  return 1;
}

const flag = (args: readonly string[], name: string) => {
  const i = args.indexOf(name);
  return i === -1 ? undefined : args[i + 1];
};

function pr(
  args: readonly string[],
  stateFile: string,
  state: z.infer<typeof StateSchema>,
): number {
  const repo = REPO;
  const head = flag(args, '--head');
  const url = (n: number) => `https://github.com/${repo}/pull/${n}`;
  if (args[1] === 'list') {
    const wanted = (flag(args, '--state') ?? 'open').toUpperCase();
    const found = state.prs.filter(
      (p) =>
        p.repo === repo &&
        (head === undefined || p.headRef === head) &&
        (wanted === 'ALL' || p.state === wanted),
    );
    const fields = (flag(args, '--json') ?? '').split(',');
    const shown = found
      .sort((a, b) => b.number - a.number)
      .map((p) => ({
        number: p.number,
        url: url(p.number),
        title: p.title,
        state: p.state,
        headRefName: p.headRef,
        headRefOid: p.headSha,
        baseRefName: p.baseRef,
        mergeCommit: p.mergeSha === null ? null : { oid: p.mergeSha },
        isCrossRepository: false,
      }))
      .map((p) => Object.fromEntries(Object.entries(p).filter(([k]) => fields.includes(k))));
    process.stdout.write(JSON.stringify(shown));
    return 0;
  }
  if (args[1] === 'view') {
    const seen = state.prs.find((p) => p.repo === repo && url(p.number) === args[2]);
    if (seen === undefined) {
      process.stderr.write('no pull requests found\n');
      return 1;
    }
    const { title = '', text: body, state: at, headSha: headRefOid, baseRef: baseRefName } = seen;
    const [login = '', name = ''] = seen.repo.split('/');
    const about = {
      number: seen.number,
      url: url(seen.number),
      mergeCommit: seen.mergeSha === null ? null : { oid: seen.mergeSha },
      isCrossRepository: false,
      isDraft: seen.draft,
      author: { login: seen.author ?? state.viewer },
      headRefName: seen.headRef,
      headRepository: { name },
      headRepositoryOwner: { login },
      mergeable: seen.mergeable,
      reviewDecision: seen.reviewDecision ?? '',
      statusCheckRollup: seen.checks === null ? [] : [{ state: seen.checks }],
      additions: 0,
      deletions: 0,
      changedFiles: 0,
      files: [],
      comments: seen.comments
        .filter((c) => c.review === undefined)
        .map((c) => ({
          author: { login: c.author },
          body: c.body,
          createdAt: c.at ?? null,
          viewerDidAuthor: c.author === state.viewer,
        })),
      // Without the comments on the code, as the real one.
      reviews: seen.comments
        .filter((c) => c.review !== undefined)
        .map((c) => ({
          author: { login: c.author },
          body: c.body,
          state: c.review,
          submittedAt: c.at ?? null,
        })),
    };
    process.stdout.write(
      JSON.stringify({ ...about, title, body, state: at, headRefOid, baseRefName }),
    );
    return 0;
  }
  if (args[1] === 'diff') {
    const seen = state.prs.find((p) => p.repo === repo && url(p.number) === args[2]);
    process.stdout.write(seen?.diff ?? '');
    return seen === undefined ? 1 : 0;
  }
  const changes = ['merge', 'ready', 'close', 'review', 'comment', 'edit'];
  if (changes.includes(args[1] ?? '')) return change(args, stateFile, url);
  if (args[1] === 'create' && head !== undefined) {
    // As GitHub does; a `gh` that outlived a killed daemon can meet the next daemon's PR.
    const open = state.prs.find((p) => p.repo === repo && p.headRef === head && p.state === 'OPEN');
    if (open !== undefined) {
      process.stderr.write(
        `a pull request for branch "${head}" already exists:\n${url(open.number)}\n`,
      );
      return 1;
    }
    const number = Math.max(0, ...state.prs.map((p) => p.number)) + 1;
    const raw = JSON.parse(readFileSync(stateFile, 'utf8')) as { prs: unknown[] };
    raw.prs.push({
      repo,
      number,
      headRef: head,
      baseRef: flag(args, '--base'),
      draft: args.includes('--draft'),
      title: flag(args, '--title'),
      text: flag(args, '--body'),
    });
    writeState(stateFile, raw);
    process.stdout.write(`${url(number)}\n`);
    return 0;
  }
  process.stderr.write(`fake gh: unsupported command: ${args.join(' ')}\n`);
  return 1;
}

/** What changes a PR, refusing what GitHub refuses; a review or label is only in the calls. */
function change(args: readonly string[], stateFile: string, url: (n: number) => string): number {
  const raw = JSON.parse(readFileSync(stateFile, 'utf8')) as {
    viewer: string;
    prs: Record<string, unknown>[];
  };
  const pr = raw.prs.find((p) => url(Number(p['number'])) === args[2]);
  const fail = (why: string) => {
    process.stderr.write(`${why}\n`);
    return 1;
  };
  if (pr === undefined) return fail('no pull requests found');
  if (args[1] === 'ready') pr['draft'] = false;
  else if (args[1] === 'close') pr['state'] = 'CLOSED';
  else if (args[1] === 'comment') {
    const all = CommentSchema.array().parse(pr['comments'] ?? []);
    const id = Math.max(0, ...all.map((c) => c.id)) + 1;
    const body = args.find((a) => a.startsWith('--body='))?.slice('--body='.length) ?? '';
    pr['comments'] = [...all, { id, author: raw.viewer, body, at: new Date().toISOString() }];
  } else if (args[1] === 'merge') {
    const seen = flag(args, '--match-head-commit');
    if (pr['draft'] === true) return fail('GraphQL: Pull Request is still a draft');
    if (pr['mergeable'] === 'CONFLICTING') return fail('Pull request is not mergeable');
    if (seen !== undefined && seen !== (pr['headSha'] ?? '0000000aaaa')) {
      return fail('GraphQL: Head branch was modified. Review and try the merge again.');
    }
    pr['state'] = 'MERGED';
  }
  writeState(stateFile, raw);
  return 0;
}

/** A changed base is only recorded in the calls; a changed title or text is kept too. */
function patch(args: readonly string[], stateFile: string): number {
  const [, repo, number] = /^repos\/(.+)\/pulls\/(\d+)$/.exec(args[3] ?? '') ?? [];
  const raw = JSON.parse(readFileSync(stateFile, 'utf8')) as { prs: Record<string, unknown>[] };
  const pr = raw.prs.find((p) => p['repo'] === repo && p['number'] === Number(number));
  for (const field of args.filter((_, i) => args[i - 1] === '-f')) {
    const [key, ...value] = field.split('=');
    if (pr !== undefined && key === 'title') pr['title'] = value.join('=');
    if (pr !== undefined && key === 'body') pr['text'] = value.join('=');
  }
  writeState(stateFile, raw);
  return 0;
}

function repoCreate(args: readonly string[], stateFile: string, viewer: string): number {
  const name = args[2] ?? '';
  const source = flag(args, '--source');
  if (name === '' || source === undefined || flag(args, '--remote') !== 'origin') {
    process.stderr.write(`fake gh: unsupported command: ${args.join(' ')}\n`);
    return 1;
  }
  const bare = join(dirname(stateFile), 'github', viewer, `${name}.git`);
  mkdirSync(dirname(bare), { recursive: true });
  // The daemon pins gh's git to the source repository; the stand-in for GitHub is another one.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  );
  execFileSync('git', ['init', '--quiet', '--bare', bare], { env });
  execFileSync('git', ['remote', 'add', 'origin', bare], { cwd: source });
  process.stdout.write(`https://github.com/${viewer}/${name}\n`);
  return 0;
}

const [what, how, method] = process.argv.slice(2);
const changes =
  (what === 'pr' && !['list', 'view', 'diff'].includes(how ?? '')) || method === 'PATCH';
process.exitCode = changes ? locked(process.env['FAKE_GH_STATE'] ?? '', main) : main();
