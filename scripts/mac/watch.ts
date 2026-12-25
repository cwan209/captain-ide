// Checks our own pull requests on the Mac mini without anyone starting it (Luke 12/22): a LaunchAgent
// (watch.plist) starts this every 5 minutes. It looks, and again after each check, for open PRs whose
// `mac-mini` status still waits and whose Linux checks are green, and hands them to check.ts, several
// at once, one check at a time. It writes nothing but what check.ts does: the commit status. It never
// merges, pushes or publishes.
//
//   node scripts/mac/watch.ts [--dry-run]     # --dry-run only says which PRs it would check
//
// It takes only PRs from branches of this repository opened by AUTHORS, never a fork's: their code
// runs as Luke. Whoever else waits for the Mac check, a release's --full above all, goes first.
import { execFileSync, spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import { waitingFor } from '../../test/runs/runs.ts';
import { OUR_NAMES, RELEASE_REPO } from '../release/ci-run.ts';
import { buildBytes, CHECK_DIR, checkRuns, freeBytes, makeRoom } from './kept-build.ts';
import { BUILD_BYTES, diskProblem, KEPT_FREE } from './plan.ts';
import { eligible, linuxGreen, nextCheck, wanted, type Candidate } from './watch-plan.ts';

const { values } = parseArgs({ options: { 'dry-run': { type: 'boolean', default: false } } });
const api = (path: string): unknown =>
  JSON.parse(
    execFileSync('gh', ['api', `repos/${RELEASE_REPO}/${path}`], {
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
    }),
  ) as unknown;
const say = (line: string) => process.stdout.write(`${new Date().toISOString()} ${line}\n`);

function busy(): boolean {
  return checkRuns() || waitingFor('mac-check') > 0;
}

function candidates(): Candidate[] {
  const open = api('pulls?state=open&per_page=100');
  const found: Candidate[] = [];
  for (const raw of Array.isArray(open) ? (open as unknown[]) : []) {
    const pr = eligible(raw, OUR_NAMES);
    if (pr === undefined) continue;
    const ask = wanted(api(`commits/${pr.sha}/status?per_page=100`), Date.now());
    if (ask === undefined) continue;
    if (!linuxGreen(api(`commits/${pr.sha}/check-runs?per_page=100`))) continue;
    // One that conflicts with main gets a new head before it can merge.
    const full = api(`pulls/${String(pr.number)}`) as { mergeable?: unknown } | null;
    if (full?.mergeable === false) continue;
    found.push({ number: pr.number, ...ask });
  }
  return found;
}

/** Whether main has another version of these scripts: launchd starts the next run from it. */
function outdated(): boolean {
  const git = (...args: string[]) =>
    spawnSync('git', ['-C', import.meta.dirname, ...args], { stdio: 'ignore' }).status;
  if (git('fetch', '-q', 'origin', 'main') !== 0) return true;
  return (
    git('diff', '--quiet', 'HEAD', 'origin/main', '--', '../../scripts', '../../test/runs') !== 0
  );
}

// One check after the other while PRs wait: with only one look every 5 minutes the Mac stood idle
// for up to half as long as a check takes.
let last = '';
for (;;) {
  if (busy()) {
    if (values['dry-run']) say('a Mac check runs or waits already');
    break;
  }
  // Whatever else filled the disk since the last check: other jobs come before a warm build.
  if (!values['dry-run'] && makeRoom(KEPT_FREE)) say('deleted the kept build: the disk runs short');
  // Statuses stay as they are: PRs wait for the Mac, and one that ran into this would say no more.
  // Every check can do with the desktop's room (inTwoHalves).
  // The kept build counts as free, because check.ts goes on from it or deletes it.
  const full = diskProblem(freeBytes() + buildBytes(CHECK_DIR), BUILD_BYTES.desktop);
  if (full !== '') {
    say(full);
    break;
  }
  const next = nextCheck(candidates()).map(String);
  const names = next.join(' ');
  if (values['dry-run']) {
    say(next.length === 0 ? 'nothing waits' : `would check ${names}`);
    break;
  }
  // The same ones again: the check did not even get to write their status.
  if (next.length === 0 || names === last) break;
  // Asking GitHub takes seconds. A check started meanwhile may hold the same PRs, and this one, waiting
  // behind it, would write "running" over their green and test them all again (12/25).
  if (busy()) break;
  last = names;
  say(`checking ${names}`);
  // Its own exit code says a PR is red, which is no failure of the watcher.
  spawnSync(process.execPath, [join(import.meta.dirname, 'check.ts'), ...next], {
    stdio: 'inherit',
  });
  if (outdated()) break;
}
