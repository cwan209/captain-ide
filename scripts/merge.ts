// Merges PRs of this repository, and first repeats the Linux Rust check on today's main when main
// moved since a PR's own check, or when there are several, which nobody has tested together:
//
//   node scripts/merge.ts 1369             # check, re-test if needed, merge
//   node scripts/merge.ts 1369 1387 1388   # one re-test of all of them, then one after another
//   node scripts/merge.ts 1369 --dry-run   # say what it would do
//
// A PR's check tested the main of its last push. On 12/23 PRs that were green alone broke main
// together four times, the last time with a check that was five minutes old: its age says nothing,
// only whether main moved. The re-test takes about 4 minutes on GitHub
// (.github/workflows/retest.yml). It covers clippy, the Rust tests and the desktop app's UI tests, on
// Linux: not macOS and not the black-box suite.
//
// Main moves every few minutes, so a re-test takes along the PRs that merges older than this one are
// about to land, and when it passes, lands those first. If anything else landed meanwhile, it starts
// again.
//
// A PR that cannot be merged is left out and the others go on; the exit code is 1 then.
import { execFileSync } from 'node:child_process';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import {
  ahead,
  BUILD_PATHS,
  findRun,
  inBuild,
  labelOf,
  notFrom,
  parsePull,
  type Pull,
  refusal,
  takenBy,
  testedAt,
  titles,
  undecided,
} from './merge-plan.ts';
import { OUR_NAMES, RELEASE_REPO } from './release/ci-run.ts';

const REPO = `repos/${RELEASE_REPO}`;
const POLL_MS = 15_000;
const RETEST_LIMIT_MS = 20 * 60_000;
/** How long the PRs of other re-tests get to land. */
const LAND_LIMIT_MS = 2 * 60_000;
const RETESTS = 5;
/** The age of this merge: the oldest one waits for nobody. */
const SINCE = new Date();
let attempts = 0;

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
/** Reads again when GitHub fails for a moment: a 502 ended a merge after 25 minutes of re-tests (12/25). */
function get(path: string): unknown {
  for (let left = 4; ; left--)
    try {
      return JSON.parse(gh(`${REPO}/${path}`));
    } catch (e) {
      if (left === 0 || !/HTTP 5\d\d/.test(String(e))) throw e;
      say('GitHub does not answer, once more in 15 s');
      execFileSync('sleep', [String(POLL_MS / 1000)]);
    }
}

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

/** Commits on main since `when` that the Rust check depends on, by their first lines. */
const landedSince = (when: Date): string[] => [
  ...new Set(
    BUILD_PATHS.flatMap((path) =>
      titles(get(`commits?sha=main&path=${path}&per_page=100&since=${when.toISOString()}`)),
    ),
  ),
];

function changesBuild(pr: string): boolean {
  const files = gh(`${REPO}/pulls/${pr}/files?per_page=100`, '--jq', '.[].filename');
  const names = files.trim().split('\n');
  return names.length === 100 || names.some(inBuild);
}

/** Whether main moved since the PR's own check; says so. */
function isStale(pr: string, sha: string): boolean {
  if (!changesBuild(pr)) {
    say(`#${pr} changes nothing the Rust check depends on`);
    return false;
  }
  const tested = testedAt(get(`commits/${sha}/check-runs?per_page=100`));
  if (tested === undefined) {
    say(`#${pr} has no green Linux Rust check`);
    return true;
  }
  const landed = landedSince(tested);
  say(`#${pr} was checked on the main of ${tested.toISOString()}; landed since:`);
  for (const title of landed) say(`  ${title}`);
  if (landed.length === 0) say('  nothing');
  return landed.length > 0;
}

const reTests = (): unknown => get('actions/workflows/retest.yml/runs?per_page=30');

/** Open PRs that older merges are about to land, with their commits. */
async function aheadOf(own: string[]): Promise<Map<string, string>> {
  const found = new Map<string, string>();
  for (const pr of ahead(reTests(), own, SINCE, new Date())) {
    const pull = await readPull(pr);
    if (refusal(pull, OUR_NAMES) === undefined) found.set(pr, pull.sha);
  }
  return found;
}

/**
 * The PRs of `prs` that did not land, after giving them time to. A list: the keys of a Map can be gone
 * through once only, and the second look then found that everything had landed (12/24).
 */
async function notLanded(prs: string[]): Promise<string[]> {
  const end = Date.now() + LAND_LIMIT_MS;
  for (;;) {
    const left: string[] = [];
    for (const pr of prs) if (!(await readPull(pr)).merged) left.push(pr);
    if (left.length === 0 || Date.now() > end) return left;
    await sleep(POLL_MS);
  }
}

/** Runs the Rust job on the commits merged into main; undefined when it does not end. */
async function runRetest(label: string, heads: string[]): Promise<string | undefined> {
  const start = Date.now();
  gh(
    ...['-X', 'POST', `${REPO}/actions/workflows/retest.yml/dispatches`, '-f', 'ref=main'],
    ...['-f', `inputs[label]=${label}`, '-f', `inputs[heads]=${heads.join(' ')}`],
  );
  let said = false;
  while (Date.now() - start < RETEST_LIMIT_MS) {
    await sleep(POLL_MS);
    const run = findRun(reTests(), label);
    if (run === undefined) continue;
    if (!said) say(`re-test ${label}: ${run.url}`);
    said = true;
    if (run.conclusion !== undefined) return run.conclusion;
  }
  return undefined;
}

/**
 * Tests the PRs merged into main until what was tested is what main is now; why not, otherwise.
 * Returns the moment from which on nothing may have landed but them and `tested`.
 */
async function retest(
  prs: Map<string, string>,
): Promise<{ since: Date; tested: string[] } | { why: string }> {
  for (let i = 0; i < RETESTS; i++) {
    // Its owner may have merged one meanwhile.
    for (const pr of prs.keys()) {
      if (!(await readPull(pr)).merged) continue;
      leaveOut(pr, 'it is merged already');
      prs.delete(pr);
    }
    const own = [...prs.keys()];
    if (own.length === 0) return { since: new Date(), tested: own };
    const first = await aheadOf(own);
    const start = new Date();
    const label = labelOf(own, [...first.keys()], SINCE, ++attempts);
    const conclusion = await runRetest(label, [...first.values(), ...prs.values()]);
    say(`re-test: ${conclusion ?? 'did not end in 20 minutes'}`);
    if (conclusion === undefined) return { why: 'the re-test did not end' };
    const others = [...first.keys()];
    const tested = [...own, ...others];
    // The older ones passed with these: landing them here saves both sides the next round. Waiting for
    // them instead, ten green PRs took two hours (12/25).
    if (conclusion === 'success' && coveredSince(start, tested))
      for (const [pr, sha] of first) if (!(await readPull(pr)).merged) await merge(pr, sha);
    const missing = await notLanded(others);
    if (missing.length > 0) {
      say(`tested with ${missing.map((n) => `#${n}`).join(' ')}, which did not land: once more`);
      continue;
    }
    if (conclusion !== 'success' && first.size > 0) {
      say('the others have landed, and one of them may be why: once more without them');
      continue;
    }
    if (conclusion !== 'success') {
      return {
        why:
          prs.size > 1
            ? 'the re-test of all of them failed, or they conflict: try fewer at once'
            : 'merge main into it, fix what fails, push',
      };
    }
    if (coveredSince(start, tested)) return { since: start, tested };
  }
  return { why: `no re-test of ${String(RETESTS)} passed on what main is now: run this again` };
}

/** Whether nothing but `tested` landed since; says what did. */
function coveredSince(since: Date, tested: string[]): boolean {
  const others = notFrom(landedSince(since), tested);
  if (others.length > 0) say('landed since, not tested together:');
  for (const title of others) say(`  ${title}`);
  return others.length === 0;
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
    const why = refusal(pull, OUR_NAMES);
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
const running = reTests();
for (const pr of new Set(positionals)) {
  const pull = await readPull(pr);
  const other = takenBy(running, pr, SINCE, new Date());
  const why =
    refusal(pull, OUR_NAMES) ??
    (other === undefined
      ? undefined
      : `another merge.ts is landing it: ${other} (if that one was stopped, cancel its re-test and run this again)`);
  if (why === undefined) prs.set(pr, pull.sha);
  else leaveOut(pr, why);
}

const stale = [...prs].filter(([pr, sha]) => isStale(pr, sha));
let needed = stale.length > 0 || prs.size > 1;
// Landing beside a running re-test makes that one start again, and one PR was tested again and
// again for it (12/23): what the Rust check depends on joins the queue then.
if (!needed && prs.size > 0) {
  const waiting = [...(await aheadOf([...prs.keys()])).keys()];
  needed = waiting.length > 0 && [...prs.keys()].some(changesBuild);
  if (needed) say(`${waiting.map((n) => `#${n}`).join(' ')} being re-tested: lands after them`);
}
if (needed && values['dry-run']) {
  say('would re-test, then merge');
  needed = false;
}
while (prs.size > 0) {
  const result = needed ? await retest(prs) : undefined;
  if (result !== undefined && 'why' in result) {
    for (const pr of prs.keys()) leaveOut(pr, result.why);
    break;
  }
  needed = false;
  for (const [pr, sha] of prs) {
    // Right before each merge: the ones before it took a while.
    if (result !== undefined && !coveredSince(result.since, result.tested)) {
      needed = true;
      break;
    }
    await merge(pr, sha);
    prs.delete(pr);
  }
}
