// Which pull requests the Mac mini's watcher (watch.ts) checks next, apart from asking GitHub and
// starting the check.
import { STATUS, WAITS } from './plan.ts';

/** Whose pull requests may run on Luke's machine without anyone starting them. */
export const AUTHORS: readonly string[] = ['cwan209'];
/** A red batch is run again one by one, so a bigger one costs more when one PR is broken. */
export const BATCH = 8;
const MINUTE = 60_000;
/** The watcher looks only while no check runs, so "running" was left by one that was killed. */
const STALE_MS = 5 * MINUTE;
/** A lost network passes by itself; a commit that cannot be checked costs seconds. */
const RETRY_MS = 30 * MINUTE;

export interface Candidate {
  number: number;
  /** When its `mac-mini` status last changed. */
  since: number;
  /** `alone`: a batch with it was red. */
  how: 'batch' | 'alone';
}

const field = (o: unknown, key: string): unknown =>
  typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;
const list = (o: unknown, key: string): unknown[] => {
  const v = field(o, key);
  return Array.isArray(v) ? (v as unknown[]) : [];
};

/** The number and head of an open PR (one of `GET …/pulls`) the watcher may take, else undefined. */
export function eligible(
  pr: unknown,
  ours: readonly string[],
): { number: number; sha: string } | undefined {
  const head = field(pr, 'head');
  const number = field(pr, 'number');
  const sha = field(head, 'sha');
  // Its code runs as Luke: never a fork's, never a stranger's.
  if (!ours.includes(String(field(field(head, 'repo'), 'full_name')))) return undefined;
  if (!AUTHORS.includes(String(field(field(pr, 'user'), 'login')))) return undefined;
  if (field(pr, 'draft') !== false || field(field(pr, 'base'), 'ref') !== 'main') return undefined;
  return typeof number === 'number' && typeof sha === 'string' ? { number, sha } : undefined;
}

/** What the PR's `mac-mini` status (`GET …/commits/{sha}/status`) asks for, undefined: nothing now. */
export function wanted(combined: unknown, now: number): Omit<Candidate, 'number'> | undefined {
  const status = list(combined, 'statuses').find((s) => field(s, 'context') === STATUS.scoped);
  const said = String(field(status, 'description'));
  const since = Date.parse(String(field(status, 'updated_at')));
  if (Number.isNaN(since)) return undefined;
  switch (field(status, 'state')) {
    case 'pending':
      // ci.yml writes the first; check.ts the others.
      if (said.startsWith('run scripts/mac/check.ts')) return { since, how: 'batch' };
      if (said.startsWith('running')) {
        return now - since > STALE_MS ? { since, how: 'batch' } : undefined;
      }
      // The watcher starts nothing without room, so there is some again.
      if (said.startsWith(WAITS.room)) return { since, how: 'batch' };
      if (said.startsWith(WAITS.retry)) {
        return now - since > RETRY_MS ? { since, how: 'alone' } : undefined;
      }
      // The other one may be merged or gone by now; the one waiting longest is merged in first.
      if (said.startsWith('conflicts with')) return { since, how: 'batch' };
      return { since, how: 'alone' };
    case 'error':
      return now - since > RETRY_MS ? { since, how: 'alone' } : undefined;
    default:
      // Green, or red on its own: a new commit asks again.
      return undefined;
  }
}

/** Whether the Linux half (`GET …/commits/{sha}/check-runs`) is over and well. */
export function linuxGreen(checkRuns: unknown): boolean {
  // `checks` stays red until the Mac check passed.
  const runs = list(checkRuns, 'check_runs').filter((r) => field(r, 'name') !== 'checks');
  return (
    runs.length > 0 &&
    runs.every((r) => ['success', 'skipped', 'neutral'].includes(String(field(r, 'conclusion'))))
  );
}

/** The PRs of the next check: the one waiting longest, with everyone who can share its run. */
export function nextCheck(candidates: Candidate[]): number[] {
  const byAge = candidates.toSorted((a, b) => a.since - b.since);
  const [first] = byAge;
  if (first === undefined) return [];
  if (first.how === 'alone') return [first.number];
  return byAge
    .filter((c) => c.how === 'batch')
    .slice(0, BATCH)
    .map((c) => c.number);
}
