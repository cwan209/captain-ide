// A stand-in for `gh` (§17.2 fake GitHub): answers `gh api graphql --input -` from a JSON state file
// the test writes, in the shape GitHub's GraphQL API returns. Anything else fails like gh would.
import { appendFileSync, readFileSync } from 'node:fs';
import { z } from 'zod';
import { StateSchema, type CommentSchema, type FakePrSchema } from './state.ts';

function node(pr: z.infer<typeof FakePrSchema>, viewer: string) {
  const url = `https://github.com/${pr.repo}/pull/${pr.number}`;
  const comment = (c: z.infer<typeof CommentSchema>) => ({
    databaseId: c.id,
    url: `${url}#issuecomment-${c.id}`,
    body: c.body,
    authorAssociation: c.association,
    author: { login: c.author },
    ...(c.review === undefined ? {} : { state: c.review }),
  });
  return {
    number: pr.number,
    url,
    title: `PR ${pr.number}`,
    state: pr.state,
    isDraft: false,
    headRefName: pr.headRef,
    headRefOid: pr.headSha,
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

function main(): number {
  const args = process.argv.slice(2);
  const stateFile = process.env['FAKE_GH_STATE'] ?? '';
  const callsFile = process.env['FAKE_GH_CALLS'];
  if (callsFile !== undefined) appendFileSync(callsFile, `${JSON.stringify(args)}\n`);
  if (args[0] !== 'api' || args[1] !== 'graphql') {
    process.stderr.write(`fake gh: unsupported command: ${args.join(' ')}\n`);
    return 1;
  }
  const state = StateSchema.parse(JSON.parse(readFileSync(stateFile, 'utf8')));
  if (state.viewer === '') {
    process.stderr.write('To get started with GitHub CLI, please run:  gh auth login\n');
    return 4;
  }
  const body = z.object({ query: z.string() }).parse(JSON.parse(readFileSync(0, 'utf8')));
  const data: Record<string, unknown> = {
    viewer: {
      login: state.viewer,
      ...(body.query.includes('pullRequests(states: OPEN')
        ? {
            pullRequests: {
              nodes: state.prs
                .filter((p) => p.state === 'OPEN' && (p.author ?? state.viewer) === state.viewer)
                .map((p) => node(p, state.viewer)),
            },
          }
        : {}),
    },
  };
  const alias =
    /(p\d+): repository\(owner: "([^"]+)", name: "([^"]+)"\) \{ pullRequest\(number: (\d+)\)/g;
  for (const m of body.query.matchAll(alias)) {
    const pr = state.prs.find((p) => p.repo === `${m[2]}/${m[3]}` && p.number === Number(m[4]));
    data[m[1] ?? ''] = { pullRequest: pr === undefined ? null : node(pr, state.viewer) };
  }
  process.stdout.write(JSON.stringify({ data }));
  return 0;
}

process.exitCode = main();
