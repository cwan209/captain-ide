// Merges PRs of this repository, and first repeats the Linux Rust check on today's main when a PR's
// own check is old, or when there are several, which nobody has tested together:
//
//   node scripts/merge.ts 1369             # check, re-test if needed, merge
//   node scripts/merge.ts 1369 1387 1388   # one re-test of all of them, then one after another
//   node scripts/merge.ts 1369 --dry-run   # say what it would do
//
// A PR's check tested the main of its last push. On 12/23 PRs that were green alone broke main
// together three times, and 86% of merges landed on a main that had moved since. The re-test takes
// about 4 minutes on GitHub (.github/workflows/retest.yml). It covers clippy and the Rust tests on
// Linux: not macOS, not the desktop app's UI tests and not the black-box suite. A PR can still land
// while it runs, so this makes the gap small and does not close it.
//
// A PR that cannot be merged is left out and the others go on; the exit code is 1 then.
import { execFileSync } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import {
  findRun,
  needsRetest,
  parsePull,
  type Pull,
  refusal,
  testedAt,
  titles,
  undecided,
} from './merge-plan.ts';
import { RELEASE_REPO } from './release/ci-run.ts';

const REPO = `repos/${RELEASE_REPO}`;
const POLL_MS = 15_000;
const RETEST_LIMIT_MS = 20 * 60_000;

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { 'dry-run': { type: 'boolean', default: false } },
});
if (positionals.length === 0 || !positionals.every((n) => /^\d+$/.test(n))) {
  process.stderr.write('usage: node scripts/merge.ts <PR>... [--dry-run]\n');
  process.exit(2);
}

const say = (line: string) => process.stdout.write(`${line}\n`);
const gh = (...args: string[]): string =>
  execFileSync('gh', ['api', ...args], { encoding: 'utf8' });
const get = (path: string): unknown => JSON.parse(gh(`${REPO}/${path}`));

async function readPull(pr: string): Promise<Pull> {
  for (let i = 0; ; i++) {
    const pull = parsePull(get(`pulls/${pr}`));
    if (!undecided(pull) || i === 10) return pull;
    await sleep(3000);
  }
}

function leaveOut(pr: string, why: string): void {
  say(`#${pr} is not merged: ${why}`);
  process.exitCode = 1;
}

/** Rust commits on main since `when`, by their first lines. */
const landedSince = (when: Date): string[] =>
  titles(get(`commits?sha=main&path=rust&per_page=100&since=${when.toISOString()}`));

/** Whether the PR's own check is too old to trust; says why. */
function isStale(pr: string, sha: string): boolean {
  const tested = testedAt(
    get(`commits/${sha}/check-runs?check_name=rust%20(ubuntu-latest)&per_page=100`),
  );
  const landed = tested === undefined ? [] : landedSince(tested);
  const stale = needsRetest(tested, landed, new Date());
  const when =
    tested === undefined
      ? 'has no green Linux Rust check'
      : `was checked at ${tested.toISOString()}`;
  say(`#${pr} ${when}; Rust commits on main since: ${String(landed.length)}`);
  if (stale) for (const title of landed) say(`  ${title}`);
  return stale;
}

/** Runs the Rust job on the commits merged into main; false when it fails. */
async function retest(prs: Map<string, string>): Promise<boolean> {
  const start = new Date();
  const label = `${[...prs.keys()].map((n) => `#${n}`).join(' ')} at ${start.toISOString()}`;
  const heads = [...prs.values()].join(' ');
  gh(
    ...['-X', 'POST', `${REPO}/actions/workflows/retest.yml/dispatches`, '-f', 'ref=main'],
    ...['-f', `inputs[label]=${label}`, '-f', `inputs[heads]=${heads}`],
  );
  let said = false;
  while (Date.now() - start.getTime() < RETEST_LIMIT_MS) {
    await sleep(POLL_MS);
    const run = findRun(get('actions/workflows/retest.yml/runs?per_page=30'), label);
    if (run === undefined) continue;
    if (!said) say(`re-test on today's main: ${run.url}`);
    said = true;
    if (run.conclusion === undefined) continue;
    say(`re-test: ${run.conclusion}`);
    // Not a reason to start over: on a busy day something always lands.
    const landed = landedSince(start);
    if (landed.length > 0) say(`landed during the re-test, not covered by it:`);
    for (const title of landed) say(`  ${title}`);
    return run.conclusion === 'success';
  }
  say('the re-test did not end in 20 minutes');
  return false;
}

/** Merges the PR if it still stands as it was tested; says why when it does not. */
async function merge(pr: string, sha: string): Promise<void> {
  const args = [
    ...['-X', 'PUT', `${REPO}/pulls/${pr}/merge`],
    ...['-f', 'merge_method=squash', '-f', `sha=${sha}`],
  ];
  for (let left = 3; left > 0; left--) {
    // Someone may have pushed, or the PR merged just before this one conflicts with it.
    const pull = await readPull(pr);
    const why = refusal(pull, RELEASE_REPO);
    if (why !== undefined) {
      leaveOut(pr, why);
      return;
    }
    if (pull.sha !== sha) {
      leaveOut(pr, 'it has a new commit');
      return;
    }
    say(`${values['dry-run'] ? 'would run' : '$'} gh api ${args.join(' ')}`);
    if (values['dry-run']) return;
    try {
      say(gh(...args, '--jq', '.message').trim());
      return;
    } catch (e) {
      // gh has said why on stderr. Right after another merge GitHub answers "Base branch was
      // modified. Review and try the merge again."; any other refusal stands.
      if (!String(e).includes('Base branch was modified')) break;
      await sleep(5000);
    }
  }
  leaveOut(pr, 'GitHub refused');
}

const prs = new Map<string, string>();
for (const pr of new Set(positionals)) {
  const pull = await readPull(pr);
  const why = refusal(pull, RELEASE_REPO);
  if (why === undefined) prs.set(pr, pull.sha);
  else leaveOut(pr, why);
}

const stale = [...prs].filter(([pr, sha]) => isStale(pr, sha));
if (stale.length > 0 || prs.size > 1) {
  if (values['dry-run']) say('would re-test, then merge');
  else if (!(await retest(prs))) {
    for (const pr of prs.keys())
      leaveOut(
        pr,
        prs.size > 1
          ? 'the re-test of all of them failed'
          : 'merge main into it, fix what fails, push',
      );
    process.exit(1);
  }
}

for (const [pr, sha] of prs) await merge(pr, sha);
