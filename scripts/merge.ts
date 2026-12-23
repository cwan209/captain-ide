// Merges one PR of this repository, and first repeats its Linux Rust check on today's main when that
// check is old:
//
//   node scripts/merge.ts 1369             # check, re-test if needed, merge
//   node scripts/merge.ts 1369 --dry-run   # say what it would do
//
// A PR's check tested the main of its last push. On 12/23 PRs that were green alone broke main
// together three times, and 86% of merges landed on a main that had moved since. The re-test takes
// about 4 minutes on GitHub (.github/workflows/retest.yml). It covers clippy and the Rust tests on
// Linux: not macOS, not the desktop app's UI tests and not the black-box suite. A PR can still land
// while it runs, so this makes the gap small and does not close it.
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
const [pr, ...more] = positionals;
if (pr === undefined || !/^\d+$/.test(pr) || more.length > 0) {
  process.stderr.write('usage: node scripts/merge.ts <PR> [--dry-run]\n');
  process.exit(2);
}

const say = (line: string) => process.stdout.write(`${line}\n`);
const gh = (...args: string[]): string =>
  execFileSync('gh', ['api', ...args], { encoding: 'utf8' });
const get = (path: string): unknown => JSON.parse(gh(`${REPO}/${path}`));

async function readPull(): Promise<Pull> {
  for (let i = 0; ; i++) {
    const pull = parsePull(get(`pulls/${String(pr)}`));
    if (!undecided(pull) || i === 10) return pull;
    await sleep(3000);
  }
}

function orStop(pull: Pull): Pull {
  const why = refusal(pull, RELEASE_REPO);
  if (why === undefined) return pull;
  say(`#${String(pr)} is not merged: ${why}`);
  process.exit(1);
}

/** Runs the Rust job on `head` merged into main; false when it fails. */
async function retest(head: string): Promise<boolean> {
  // GitHub's clock may be a little behind this one.
  const since = new Date(Date.now() - 60_000);
  gh(
    '-X',
    'POST',
    `${REPO}/actions/workflows/retest.yml/dispatches`,
    '-f',
    'ref=main',
    '-f',
    `inputs[head]=${head}`,
  );
  let said = false;
  while (Date.now() - since.getTime() < RETEST_LIMIT_MS) {
    await sleep(POLL_MS);
    const run = findRun(get('actions/workflows/retest.yml/runs?per_page=30'), head, since);
    if (run === undefined) continue;
    if (!said) say(`re-test on today's main: ${run.url}`);
    said = true;
    if (run.conclusion === undefined) continue;
    say(`re-test: ${run.conclusion}`);
    return run.conclusion === 'success';
  }
  say('the re-test did not end in 20 minutes');
  return false;
}

const { sha } = orStop(await readPull());
const tested = testedAt(
  get(`commits/${sha}/check-runs?check_name=rust%20(ubuntu-latest)&per_page=100`),
);
const landed =
  tested === undefined
    ? []
    : titles(get(`commits?sha=main&path=rust&per_page=100&since=${tested.toISOString()}`));

if (needsRetest(tested, landed, new Date())) {
  say(
    tested === undefined
      ? 'no green Linux Rust check on this commit'
      : `its Rust check started at ${tested.toISOString()}; ${String(landed.length)} Rust commits landed since:`,
  );
  for (const title of landed) say(`  ${title}`);
  if (values['dry-run']) {
    say('would re-test, then merge');
    process.exit(0);
  }
  if (!(await retest(sha))) {
    say(`#${pr} is not merged: merge main into it, fix what fails, push`);
    process.exit(1);
  }
  // Someone may have pushed, or main may have taken a conflicting change, in the meantime.
  if (orStop(await readPull()).sha !== sha) {
    say(`#${pr} is not merged: it has a new commit`);
    process.exit(1);
  }
} else {
  say(landed.length === 0 ? 'no Rust commit landed since its check' : 'its Rust check is fresh');
}

const merge = [
  '-X',
  'PUT',
  `${REPO}/pulls/${pr}/merge`,
  '-f',
  'merge_method=squash',
  '-f',
  `sha=${sha}`,
];
say(`${values['dry-run'] ? 'would run' : '$'} gh api ${merge.join(' ')}`);
if (!values['dry-run']) say(gh(...merge, '--jq', '.message').trim());
