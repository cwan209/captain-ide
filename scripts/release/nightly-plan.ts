// What the Mac mini's main-prerelease job (nightly.ts) does next, from GitHub's state alone, so a
// rerun after a crash or a reboot picks up where the last one stopped.
//
// A main prerelease is `v<next patch>-main.<yyyymmddHHMM UTC>`: semver orders it above the last
// stable release and below the next one, so `capi upgrade` (which follows the newest release) moves
// to it, and a later stable release still wins.

export const MAIN_TAG = /^v(\d+)\.(\d+)\.(\d+)-main\.(\d{12})$/;
const STABLE_TAG = /^v(\d+)\.(\d+)\.(\d+)$/;

export interface Rel {
  tag: string;
  prerelease: boolean;
  draft: boolean;
  createdAt: string;
}

/** A "Release build" run on main (its run-name carries the version it was dispatched with). */
export interface Run {
  id: number;
  version: string;
  sha: string;
  status: string;
  conclusion: string | null;
  createdAt: string;
}

export type Step =
  | { kind: 'publish'; run: Run }
  | { kind: 'dispatch'; version: string }
  | { kind: 'wait'; why: string };

export interface State {
  releases: Rel[];
  runs: Run[];
  mainSha: string;
  /** The commit each published main prerelease was built from, by tag. */
  releasedSha: Map<string, string>;
  now: Date;
  everyHours: number;
}

/** The build time inside a main tag, '' for any other tag. */
const builtAt = (tag: string) => MAIN_TAG.exec(tag)?.[4] ?? '';

const newestFirst = (a: { createdAt: string }, b: { createdAt: string }) =>
  b.createdAt.localeCompare(a.createdAt);

function stamp(d: Date): string {
  return d.toISOString().slice(0, 16).replace(/[-T:]/g, '');
}

/** The next main prerelease's tag: one patch above the newest stable release. */
export function nextVersion(releases: Rel[], now: Date): string {
  let best: [number, number, number] = [0, 0, 0];
  for (const r of releases) {
    const m = r.draft ? null : STABLE_TAG.exec(r.tag);
    if (m === null) continue;
    const v: [number, number, number] = [Number(m[1]), Number(m[2]), Number(m[3])];
    if (compare(v, best) > 0) best = v;
  }
  return `v${best[0]}.${best[1]}.${best[2] + 1}-main.${stamp(now)}`;
}

function compare(a: [number, number, number], b: [number, number, number]): number {
  return a[0] - b[0] || a[1] - b[1] || a[2] - b[2];
}

export function plan(s: State): Step {
  const published = new Set(s.releases.map((r) => r.tag));
  const mainRuns = s.runs.filter((r) => MAIN_TAG.test(r.version)).sort(newestFirst);
  const lastRelease = s.releases.filter((r) => MAIN_TAG.test(r.tag)).sort(newestFirst)[0];

  // A green build nobody published yet, newer than the last main prerelease.
  const ready = mainRuns.find(
    (r) =>
      r.status === 'completed' &&
      r.conclusion === 'success' &&
      !published.has(r.version) &&
      (lastRelease === undefined || builtAt(r.version) > builtAt(lastRelease.tag)),
  );
  if (ready !== undefined) return { kind: 'publish', run: ready };

  const running = mainRuns.find((r) => r.status !== 'completed');
  if (running !== undefined) return { kind: 'wait', why: `run ${running.id} is ${running.status}` };

  if (lastRelease !== undefined && s.releasedSha.get(lastRelease.tag) === s.mainSha)
    return { kind: 'wait', why: `${lastRelease.tag} is main` };
  // A red build of this very commit: try again only once main moves.
  const last = mainRuns[0];
  if (last?.sha === s.mainSha)
    return {
      kind: 'wait',
      why: `run ${last.id} of main ${s.mainSha.slice(0, 12)} ended ${last.conclusion ?? 'without a result'}`,
    };

  const since = [lastRelease?.createdAt, last?.createdAt]
    .filter((t): t is string => t !== undefined)
    .map((t) => Date.parse(t))
    .reduce((a, b) => Math.max(a, b), 0);
  const due = since + s.everyHours * 3600_000;
  if (s.now.getTime() < due)
    return { kind: 'wait', why: `next build after ${new Date(due).toISOString()}` };
  return { kind: 'dispatch', version: nextVersion(s.releases, s.now) };
}

/** Main prereleases past the newest `keep`, oldest last: safe to delete, a rebuild gives them back. */
export function prunable(releases: Rel[], keep: number): string[] {
  return releases
    .filter((r) => MAIN_TAG.test(r.tag))
    .sort(newestFirst)
    .slice(keep)
    .map((r) => r.tag);
}
