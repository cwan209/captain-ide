// Main prereleases for `capi upgrade` (Luke 12/21): run on the Mac mini that holds the release key,
// every 30 minutes by a LaunchAgent (nightly.plist). Each run takes one step (nightly-plan.ts):
//
//   - dispatch "Release build" on main with version v<next patch>-main.<time> when main moved and
//     the last build is at least --every hours old (the build reruns the whole Linux CI first, so a
//     red main publishes nothing);
//   - once that run is green, check out its exact commit in --checkout and let release.ts test and
//     build the macOS half here, add the run's Linux tarball, sign, and publish a prerelease;
//   - delete main prereleases past the newest --keep (a rebuild of the commit gives one back).
//
//   node scripts/release/nightly.ts [--checkout ~/repos/captain-release] [--every 6] [--keep 10]
//                                   [--dry-run]
//
// The key never leaves this machine; GitHub only builds the Linux tarball. The checkout is a clone of its own that
// nothing else edits: release.ts refuses a dirty tree.
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import { RELEASE_REPO, RELEASE_WORKFLOW } from './ci-run.ts';
import { MAIN_TAG, plan, prunable, type Rel, type Run } from './nightly-plan.ts';

const { values } = parseArgs({
  options: {
    checkout: { type: 'string', default: join(homedir(), 'repos', 'captain-release') },
    every: { type: 'string', default: '6' },
    keep: { type: 'string', default: '10' },
    'dry-run': { type: 'boolean', default: false },
  },
});
const everyHours = Number(values.every);
const keep = Number(values.keep);
if (!(everyHours > 0) || !(keep >= 1))
  throw new Error('--every <hours> and --keep <n> are positive');
const dry = values['dry-run'];
const workflow = RELEASE_WORKFLOW.split('/').pop() ?? '';

const gh = (...args: string[]) => execFileSync('gh', args, { encoding: 'utf8' });
const api = (path: string): unknown => JSON.parse(gh('api', path)) as unknown;
const say = (line: string) => process.stdout.write(`${new Date().toISOString()} ${line}\n`);

function str(o: unknown, key: string): string {
  const v = typeof o === 'object' && o !== null ? (o as Record<string, unknown>)[key] : undefined;
  return typeof v === 'string' ? v : '';
}
const list = (o: unknown, key?: string): unknown[] => {
  const v = key === undefined ? o : (o as Record<string, unknown> | null)?.[key];
  return Array.isArray(v) ? (v as unknown[]) : [];
};

const releasesRaw = list(api(`repos/${RELEASE_REPO}/releases?per_page=100`));
const releases: Rel[] = releasesRaw.map((r) => ({
  tag: str(r, 'tag_name'),
  prerelease: (r as { prerelease?: unknown }).prerelease === true,
  draft: (r as { draft?: unknown }).draft === true,
  createdAt: str(r, 'created_at'),
}));
// The run-name is "Release build <version>" (release-build.yml); older runs carry none.
const runs: Run[] = list(
  api(
    `repos/${RELEASE_REPO}/actions/workflows/${workflow}/runs?branch=main&event=workflow_dispatch&per_page=30`,
  ),
  'workflow_runs',
).map((r) => ({
  id: Number((r as { id?: unknown }).id),
  version: str(r, 'display_title').replace(/^Release build /, ''),
  sha: str(r, 'head_sha'),
  status: str(r, 'status'),
  conclusion: str(r, 'conclusion') || null,
  createdAt: str(r, 'created_at'),
}));
const mainSha = str(api(`repos/${RELEASE_REPO}/commits/main`), 'sha');
const releasedSha = new Map<string, string>();
for (const r of releases.filter((x) => MAIN_TAG.test(x.tag)).slice(0, 3)) {
  const ref = api(`repos/${RELEASE_REPO}/commits/${r.tag}`);
  releasedSha.set(r.tag, str(ref, 'sha'));
}

const step = plan({ releases, runs, mainSha, releasedSha, now: new Date(), everyHours });
switch (step.kind) {
  case 'wait':
    say(`waiting: ${step.why}`);
    break;
  case 'dispatch':
    say(`dispatching ${workflow} on main ${mainSha.slice(0, 12)} as ${step.version}`);
    if (!dry)
      gh(
        'api',
        '-X',
        'POST',
        `repos/${RELEASE_REPO}/actions/workflows/${workflow}/dispatches`,
        '-f',
        'ref=main',
        '-f',
        `inputs[version]=${step.version}`,
      );
    break;
  case 'publish': {
    const { run } = step;
    say(`publishing ${run.version} from run ${run.id} (${run.sha.slice(0, 12)})`);
    if (dry) break;
    const dir = values.checkout;
    const git = (...args: string[]) =>
      execFileSync('git', ['-C', dir, ...args], { stdio: 'inherit' });
    if (!existsSync(join(dir, '.git')))
      execFileSync('git', ['clone', `https://github.com/${RELEASE_REPO}.git`, dir], {
        stdio: 'inherit',
      });
    git('fetch', '--quiet', 'origin', 'main');
    git('checkout', '--quiet', '--detach', run.sha);
    execFileSync(
      process.execPath,
      [
        'scripts/release/release.ts',
        '--tag',
        run.version,
        '--from-run',
        String(run.id),
        '--publish',
      ],
      { cwd: dir, stdio: 'inherit' },
    );
    say(`published ${run.version}`);
    break;
  }
}

for (const tag of prunable(releases, keep)) {
  say(`deleting old main prerelease ${tag}`);
  if (!dry) gh('release', 'delete', tag, '-R', RELEASE_REPO, '--cleanup-tag', '--yes');
}
