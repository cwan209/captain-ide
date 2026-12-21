// Make a release (TECH_DESIGN §7.8) on the machine that holds the offline signing key:
//
//   node scripts/release/release.ts --tag v0.2.0                  # build + sign into dist/release/<tag>/
//   node scripts/release/release.ts --tag v0.2.0 --from-run <id>  # sign what CI's "Release build" built
//     (a workflow_dispatch run on main, from this very commit: see ci-run.ts)
//   node scripts/release/release.ts --tag v0.2.0 --publish        # …and create the GitHub release
//   node scripts/release/release.ts --tag v0.1.0 --impl ts        # the frozen v1 (Node) tarballs
//
// v2 (default): the Rust tarballs from build-rust.ts for macOS arm64 and x64 (cross-built on one
// Mac) and, from a CI run, Linux x64. Each gets the raw `.sig` (what `capi self-update` checks) and
// the `.sshsig` (what install.sh checks with ssh-keygen). The key never leaves this machine: CI
// only builds; signing and publishing happen here.
//
// Assets use stable names (captain-darwin-arm64.tar.gz, .sig, .sshsig) so install.sh can fetch
// releases/download/<tag>/<name>; install.sh itself is attached too.
//
// Publishing a v2 release makes it the one `capi self-update` and install.sh pick, for v1 installs
// too: that is the switch (V2-RUST §7), so it waits for Luke's go.
import { execFileSync } from 'node:child_process';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { RELEASE_REPO, releaseRunProblems } from './ci-run.ts';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    tag: { type: 'string' },
    publish: { type: 'boolean', default: false },
    key: { type: 'string' },
    impl: { type: 'string', default: 'rust' },
    'from-run': { type: 'string' },
  },
});
const tag = values.tag;
// Semver, so `capi self-update` can order releases (it refuses to go back to an older one).
if (tag === undefined || !/^v\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/.test(tag))
  throw new Error('--tag vX.Y.Z or vX.Y.Z-pre.N');
if (values.impl !== 'rust' && values.impl !== 'ts') throw new Error('--impl rust|ts');
const rust = values.impl === 'rust';
const dirty =
  execFileSync('git', ['status', '--porcelain', '--untracked-files=no'], { cwd: root })
    .toString()
    .trim() !== '';
if (dirty) throw new Error('commit first: a release is built from a clean checkout');

const out = join(root, 'dist', 'release', tag);
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const node = (...args: string[]) =>
  execFileSync(process.execPath, args, { cwd: root, stdio: 'inherit' });

/** The VERSION file inside a tarball, '' when it has none. */
function versionIn(tarball: string): string {
  const entry = execFileSync('tar', ['-tzf', tarball])
    .toString()
    .split('\n')
    .find((e) => /^captain-[^/]+\/VERSION$/.test(e));
  return entry === undefined
    ? ''
    : execFileSync('tar', ['-xzOf', tarball, entry]).toString().trim();
}

/** Copy a built tarball to its stable asset name. */
function take(stage: string, asset: string): string {
  const built = readdirSync(stage).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error(`no tarball in ${stage}`);
  const dest = join(out, asset);
  copyFileSync(join(stage, built), dest);
  return dest;
}

const tarballs: string[] = [];
if (values['from-run'] !== undefined) {
  if (!/^\d+$/.test(values['from-run'])) throw new Error('--from-run <numeric run id>');
  const problems = releaseRunProblems(
    JSON.parse(
      execFileSync('gh', [
        'api',
        `repos/${RELEASE_REPO}/actions/runs/${values['from-run']}`,
      ]).toString(),
    ) as unknown,
    execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root }).toString().trim(),
  );
  if (problems.length > 0)
    throw new Error(`refusing to sign CI run ${values['from-run']}: ${problems.join('; ')}`);
  const ci = join(out, 'ci');
  execFileSync('gh', ['run', 'download', values['from-run'], '-R', RELEASE_REPO, '-D', ci], {
    stdio: 'inherit',
  });
  const head = execFileSync('git', ['rev-parse', '--short=12', 'HEAD'], { cwd: root })
    .toString()
    .trim();
  for (const artifact of readdirSync(ci)) {
    // Artifacts are named captain-<os>-<arch>; each holds one captain-<hash>-<os>-<arch>.tar.gz.
    const m = /^captain-(darwin|linux)-(arm64|x64)$/.exec(artifact);
    if (m === null) continue;
    const built = readdirSync(join(ci, artifact)).find((f) => f.endsWith('.tar.gz'));
    if (!built?.startsWith(`captain-${head}-`))
      throw new Error(`${artifact} was not built from HEAD ${head} (${built ?? 'empty'})`);
    // The signed VERSION is what self-update trusts: run "Release build" with version=<tag>.
    const inside = versionIn(join(ci, artifact, built));
    if (inside !== tag)
      throw new Error(
        `${artifact} carries VERSION '${inside}', not ${tag}: rebuild with version=${tag}`,
      );
    tarballs.push(take(join(ci, artifact), `${artifact}.tar.gz`));
  }
  rmSync(ci, { recursive: true, force: true });
} else if (rust) {
  for (const [target, asset] of [
    ['aarch64-apple-darwin', 'captain-darwin-arm64.tar.gz'],
    ['x86_64-apple-darwin', 'captain-darwin-x64.tar.gz'],
  ] as const) {
    const stage = join(out, `build-${target}`);
    node('scripts/release/build-rust.ts', '--out', stage, '--target', target, '--version', tag);
    tarballs.push(take(stage, asset));
    rmSync(stage, { recursive: true, force: true });
  }
  process.stdout.write('no Linux tarball: use --from-run with a "Release build" CI run for one\n');
} else {
  for (const arch of ['arm64', 'x64']) {
    const stage = join(out, `build-${arch}`);
    node('scripts/release/build.ts', '--out', stage, '--arch', arch);
    tarballs.push(take(stage, `captain-darwin-${arch}.tar.gz`));
    rmSync(stage, { recursive: true, force: true });
  }
}
if (tarballs.length === 0) throw new Error('nothing to release');

const assets: string[] = [];
for (const t of tarballs) {
  node(
    'scripts/release/sign.ts',
    'sign',
    t,
    ...(values.key === undefined ? [] : ['--key', values.key]),
  );
  assets.push(t, `${t}.sig`, ...(existsSync(`${t}.sshsig`) ? [`${t}.sshsig`] : []));
}
copyFileSync(join(root, 'scripts', rust ? 'install.sh' : 'install-ts.sh'), join(out, 'install.sh'));
assets.push(join(out, 'install.sh'));
const sums = execFileSync('shasum', ['-a', '256', ...assets.map((a) => a.slice(out.length + 1))], {
  cwd: out,
}).toString();
writeFileSync(join(out, 'SHA256SUMS'), sums);
assets.push(join(out, 'SHA256SUMS'));
process.stdout.write(readFileSync(join(out, 'SHA256SUMS'), 'utf8'));

if (values.publish) {
  execFileSync(
    'gh',
    [
      'release',
      'create',
      tag,
      ...assets,
      // The tag names the commit that was built, not whatever main is by now.
      '--target',
      execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root }).toString().trim(),
      '--title',
      `Captain ${tag}`,
      '--notes',
      'Install: see README (sh install.sh).',
      // v0.1.0-pre.2 and the like; install.sh and self-update still find them (newest stable first).
      ...(tag.includes('-') ? ['--prerelease'] : []),
    ],
    { cwd: root, stdio: 'inherit' },
  );
}
