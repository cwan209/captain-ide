// What red-main.ts makes of GitHub's answers, apart from asking GitHub.
// No zod: the CI job that runs this installs no packages.

const field = (o: unknown, key: string): unknown =>
  typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;
const items = (o: unknown): unknown[] => (Array.isArray(o) ? o : []);
const text = (value: unknown): string => (typeof value === 'string' ? value : '');

export interface Job {
  id: number;
  name: string;
}

/** The failed jobs that did the work, from `GET /actions/runs/{id}/jobs`: `x` only sums up `x (1/3)`. */
export function failedJobs(json: unknown): Job[] {
  const jobs = items(field(json, 'jobs')).map((j) => ({
    id: Number(field(j, 'id')),
    name: text(field(j, 'name')),
    failed: field(j, 'conclusion') === 'failure',
  }));
  return jobs
    .filter((j) => j.failed && !jobs.some((o) => o.name.startsWith(`${j.name} (`)))
    .map(({ id, name }) => ({ id, name }));
}

/** The failed tests a job's log names, or the job itself when it names none (clippy, a timeout). */
export function failures(job: string, log: string): string[] {
  const found = new Set<string>();
  // eslint-disable-next-line no-control-regex -- vitest colours its lines
  for (const line of log.replace(/\x1b\[[0-9;]*m/g, '').split('\n')) {
    const said = line.replace(/^\S+Z /, '').trim();
    const test = /^FAIL +(.+)$/.exec(said)?.[1] ?? /^test (\S+) \.\.\. FAILED$/.exec(said)?.[1];
    if (test !== undefined) found.add(test.replaceAll('`', "'"));
  }
  return found.size > 0 ? [...found] : [`job ${job}`];
}

export interface Before {
  /** The commit the last red run tested. */
  sha: string | undefined;
  failed: Set<string>;
}

/** What earlier red runs wrote into the issue. Anybody can comment there: only CI's own posts count. */
export function before(posts: unknown): Before {
  const found: Before = { sha: undefined, failed: new Set() };
  for (const post of items(posts)) {
    if (field(field(post, 'user'), 'login') !== 'github-actions[bot]') continue;
    const body = text(field(post, 'body'));
    const sha = /^Heavy CI on main is red at ([0-9a-f]{40})\./.exec(body)?.[1];
    if (sha === undefined) continue;
    found.sha = sha;
    for (const [, test] of body.matchAll(/^- `([^`]+)`$/gm)) if (test) found.failed.add(test);
  }
  return found;
}

export interface Commit {
  title: string;
  pr: string | undefined;
  files: string[];
}

/** From `git log --name-only --format=%x00%s`. */
export const commits = (log: string): Commit[] =>
  log
    .split('\0')
    .slice(1)
    .map((entry) => {
      const [title = '', ...files] = entry.split('\n').filter((l) => l !== '');
      return { title, pr: /\(#(\d+)\)$/.exec(title)?.[1], files };
    });

const TESTED = ['rust/', 'test/', 'packages/protocol/'];
/** The black-box suite runs no desktop app. */
const APP = /^rust\/crates\/captain-(desktop|web)\//;

const testFile = (failure: string): string | undefined => /^(test\/\S+)/.exec(failure)?.[1];

const changesTestOf = (c: Commit, failed: string[]): boolean =>
  failed.some((f) => c.files.includes(testFile(f) ?? ''));

/** The commits that can have broken `failed`; first those that changed a failing test file. */
export function suspects(all: Commit[], failed: string[]): Commit[] {
  const blackBox = failed.every((f) => testFile(f) !== undefined);
  const able = all.filter((c) =>
    c.files.some((f) => TESTED.some((t) => f.startsWith(t)) && !(blackBox && APP.test(f))),
  );
  const [first, rest] = [true, false].map((want) =>
    able.filter((c) => changesTestOf(c, failed) === want),
  );
  return [...(first ?? []), ...(rest ?? [])];
}

/** A title must not notify anybody. */
const quiet = (title: string): string => title.replaceAll('@', '@\u200b');

/** The part of the issue that says what is new and where it can come from. */
export function report(
  failed: string[],
  known: Set<string>,
  able: Commit[],
  branchOf: (pr: string) => string,
): string {
  const fresh = failed.filter((f) => !known.has(f));
  const old = failed.filter((f) => known.has(f));
  const list = (names: string[]) => names.map((n) => `- \`${n}\``);
  const lines: string[] = [];
  if (fresh.length > 0) {
    lines.push('**Failing for the first time**', ...list(fresh), '');
    lines.push(
      '**Can come from** (landed since the run before; first those that changed the test)',
    );
    for (const c of able) {
      const branch = c.pr === undefined ? '' : `, branch \`${branchOf(c.pr)}\``;
      const near = changesTestOf(c, fresh) ? ', **changed the failing test file**' : '';
      lines.push(`- ${quiet(c.title)}${branch}${near}`);
    }
    if (able.length === 0) lines.push('- none of them: more likely a test that races');
    lines.push('');
  }
  if (old.length > 0) lines.push('**Still failing**', ...list(old), '');
  return lines.join('\n');
}
