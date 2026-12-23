// What merge.ts decides from GitHub's answers, apart from asking GitHub.
// No zod: this runs in a checkout without node_modules, where a merge often happens.

/** What the Linux Rust check depends on; the snapshot and some scripts are read by Rust code. */
export const BUILD_PATHS = ['rust', 'packages/protocol', 'scripts'];

/** Whether a changed file can turn the Linux Rust check red. */
export const inBuild = (file: string): boolean => BUILD_PATHS.some((p) => file.startsWith(`${p}/`));

const field = (o: unknown, key: string): unknown =>
  typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;

function text(o: unknown, key: string): string {
  const value = field(o, key);
  if (typeof value !== 'string') throw new Error(`GitHub's answer has no text '${key}'`);
  return value;
}

function list(value: unknown): unknown[] {
  if (!Array.isArray(value)) throw new Error("GitHub's answer has no list where one belongs");
  return value;
}

export interface Pull {
  state: string;
  merged: boolean;
  draft: boolean;
  mergeable: string;
  sha: string;
  /** The repository its branch is in; undefined when that was deleted. */
  from: unknown;
}

/** From `GET /repos/{repo}/pulls/{n}`. */
export function parsePull(json: unknown): Pull {
  const head = field(json, 'head');
  const sha = text(head, 'sha');
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error(`'${sha}' is not a commit`);
  return {
    state: text(json, 'state'),
    // Anything but a plain no keeps the PR from being merged.
    merged: field(json, 'merged') !== false,
    draft: field(json, 'draft') !== false,
    mergeable: text(json, 'mergeable_state'),
    sha,
    from: field(field(head, 'repo'), 'full_name'),
  };
}

/** GitHub works out `mergeable_state` when asked, and says `unknown` until it has. */
export const undecided = (pr: Pull): boolean => pr.state === 'open' && pr.mergeable === 'unknown';

/** Why the PR cannot be merged now; undefined when it can. */
export function refusal(pr: Pull, repo: string): string | undefined {
  if (pr.merged) return 'it is merged already';
  if (pr.state !== 'open') return 'it is closed';
  if (pr.draft) return 'it is a draft';
  if (pr.from !== repo) return 'it comes from a fork: a person decides about that';
  if (pr.mergeable !== 'clean')
    return `GitHub says '${pr.mergeable}', not 'clean': a check is missing or red, or it conflicts with main`;
  return undefined;
}

/**
 * When the main that the newest green Linux Rust job tested was read; undefined when none is green.
 * GitHub merges a PR into main as it is when the push comes in, and the job may start minutes later:
 * the first job of the same push counts, and a minute before it.
 */
export function testedAt(json: unknown): Date | undefined {
  const suite = (c: unknown) => field(field(c, 'check_suite'), 'id');
  const all = list(field(json, 'check_runs')).filter(
    (c) => typeof field(c, 'started_at') === 'string',
  );
  const newest = all
    .filter(
      (c) => field(c, 'name') === 'rust (ubuntu-latest)' && field(c, 'conclusion') === 'success',
    )
    .sort((x, y) => text(x, 'started_at').localeCompare(text(y, 'started_at')))
    .at(-1);
  if (newest === undefined) return undefined;
  const first = all
    .filter((c) => suite(c) === suite(newest))
    .map((c) => text(c, 'started_at'))
    .sort()[0];
  return new Date(new Date(first ?? text(newest, 'started_at')).getTime() - 60_000);
}

/** First lines of the commits in GitHub's list. */
export const titles = (json: unknown): string[] =>
  list(json).map((c) => text(field(c, 'commit'), 'message').split('\n')[0] ?? '');

/** The commits that are not one of these PRs: a squash merge ends its first line with the number. */
export const notFrom = (landed: string[], prs: string[]): string[] =>
  landed.filter((title) => !prs.some((n) => title.endsWith(`(#${n})`)));

const label = (prs: string[]): string => prs.map((n) => `#${n}`).join(' ');

/** What a re-test is called. Others read from it what is about to land. */
export const labelOf = (own: string[], ahead: string[], start: Date): string =>
  `${label(own)} at ${start.toISOString()}${ahead.length > 0 ? ` with ${label(ahead)}` : ''}`;

/** A re-test that ended longer ago has merged its PRs, or will not. */
const LANDS_WITHIN_MS = 2 * 60_000;

/**
 * The PRs other re-tests are about to land. Not those of a re-test that already counts on one of
 * `own` to land first: each would wait for the other.
 */
export function ahead(json: unknown, own: string[], now: Date): string[] {
  const found = new Set<string>();
  for (const run of list(field(json, 'workflow_runs'))) {
    const landing =
      field(run, 'status') !== 'completed' ||
      (field(run, 'conclusion') === 'success' &&
        now.getTime() - new Date(text(run, 'updated_at')).getTime() < LANDS_WITHIN_MS);
    const [, theirs, , first] =
      /^Re-test ((#\d+ ?)+) at \S+(?: with (.*))?$/.exec(text(run, 'display_title')) ?? [];
    if (!landing || theirs === undefined) continue;
    const numbers = (s: string | undefined) => (s?.match(/\d+/g) ?? []) as string[];
    if (numbers(first).some((n) => own.includes(n))) continue;
    for (const n of numbers(theirs)) if (!own.includes(n)) found.add(n);
  }
  return [...found].sort((x, y) => Number(x) - Number(y));
}

export interface Run {
  url: string;
  /** success, failure, …; undefined while it runs. */
  conclusion: string | undefined;
}

/** The re-test started with this label (the run's title carries it). */
export function findRun(json: unknown, label: string): Run | undefined {
  const run = list(field(json, 'workflow_runs')).find(
    (r) => field(r, 'display_title') === `Re-test ${label}`,
  );
  if (run === undefined) return undefined;
  const done = field(run, 'status') === 'completed';
  return { url: text(run, 'html_url'), conclusion: done ? text(run, 'conclusion') : undefined };
}
