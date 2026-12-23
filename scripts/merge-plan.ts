// What merge.ts decides from GitHub's answers, apart from asking GitHub.
// No zod: this runs in a checkout without node_modules, where a merge often happens.

/** A check younger than this is not repeated: main moves faster than any check can follow. */
export const FRESH_MIN = 10;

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

/** When the newest green run of the Linux Rust job started; undefined when there is none. */
export function testedAt(json: unknown): Date | undefined {
  const last = list(field(json, 'check_runs'))
    .filter(
      (c) => field(c, 'name') === 'rust (ubuntu-latest)' && field(c, 'conclusion') === 'success',
    )
    .map((c) => text(c, 'started_at'))
    .sort()
    .at(-1);
  return last === undefined ? undefined : new Date(last);
}

/** First lines of the commits in GitHub's list. */
export const titles = (json: unknown): string[] =>
  list(json).map((c) => text(field(c, 'commit'), 'message').split('\n')[0] ?? '');

/** Whether the check is too old to trust, given the Rust commits on main since it started. */
export const needsRetest = (tested: Date | undefined, landed: string[], now: Date): boolean =>
  tested === undefined ||
  (landed.length > 0 && now.getTime() - tested.getTime() > FRESH_MIN * 60_000);

export interface Run {
  url: string;
  /** success, failure, …; undefined while it runs. */
  conclusion: string | undefined;
}

/** The re-test of `head` started at `since` or later. */
export function findRun(json: unknown, head: string, since: Date): Run | undefined {
  const run = list(field(json, 'workflow_runs')).find(
    (r) =>
      field(r, 'display_title') === `Re-test ${head}` && new Date(text(r, 'created_at')) >= since,
  );
  if (run === undefined) return undefined;
  const done = field(run, 'status') === 'completed';
  return { url: text(run, 'html_url'), conclusion: done ? text(run, 'conclusion') : undefined };
}
