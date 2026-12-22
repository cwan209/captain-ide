// Make a release (TECH_DESIGN §7.8) on the machine that holds the offline signing key:
//
//   node scripts/release/release.ts --tag v0.2.0 --from-run <id>  # build + sign into dist/release/<tag>/
//     (the Linux tarball comes from that "Release build" run: a workflow_dispatch run on main, from
//     this very commit, see ci-run.ts; without --from-run the release has no Linux tarball)
//   node scripts/release/release.ts --tag v0.2.0 --publish-signed # publish those very files, no rebuild
//   node scripts/release/release.ts --tag v0.2.0 --from-run <id> --publish   # both in one go
//   node scripts/release/release.ts --tag v0.1.0 --impl ts        # the frozen v1 (Node) tarballs
//
// v2 (default): the Rust tarballs from build-rust.ts, macOS arm64 and x64 built here (Luke 12/22:
// GitHub had no macOS runners) and Linux x64 from CI. Nothing is built before the commit passed the
// whole macOS check on this Mac (scripts/mac/check.ts <sha> --full), and the arm64 tarball is
// installed and started once before it is signed. Each gets the raw `.sig` (what `capi self-update`
// checks) and the `.sshsig` (what install.sh checks with ssh-keygen). The key never leaves this
// machine: signing and publishing happen here.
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
  statfsSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { makeRoom } from '../mac/kept-build.ts';
import {
  BUILD_BYTES,
  cleanEnv,
  diskProblem,
  macCheckPassed,
  RESERVE,
  STATUS,
} from '../mac/plan.ts';
import { RELEASE_REPO, releaseRunProblems } from './ci-run.ts';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    tag: { type: 'string' },
    publish: { type: 'boolean', default: false },
    'publish-signed': { type: 'boolean', default: false },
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
const node = (...args: string[]) =>
  execFileSync(process.execPath, args, { cwd: root, stdio: 'inherit' });
const head = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root }).toString().trim();

if (values['publish-signed']) {
  // The files someone verified are the files that go out: a rebuild would differ from them.
  execFileSync('shasum', ['-a', '256', '-c', 'SHA256SUMS'], { cwd: out, stdio: 'inherit' });
  // Only what the sums cover, whatever else lies there.
  const files = readFileSync(join(out, 'SHA256SUMS'), 'utf8')
    .split('\n')
    .flatMap((l) => l.split(/\s+/)[1] ?? []);
  const built = files.filter((x) => x.endsWith('.tar.gz'));
  if (built.length === 0) throw new Error(`nothing signed in ${out}`);
  for (const f of built) {
    const hash = fileIn(join(out, f), 'BUILD_HASH');
    const version = fileIn(join(out, f), 'VERSION');
    if (hash !== head.slice(0, 12) || version !== tag)
      throw new Error(`${f} is ${version} from ${hash}, not ${tag} from ${head.slice(0, 12)}`);
    for (const sig of [`${f}.sig`, `${f}.sshsig`])
      if (!files.includes(sig)) throw new Error(`${sig} is missing: sign first`);
  }
  publish([...files, 'SHA256SUMS'].map((f) => join(out, f)));
  process.exit(0);
}

if (rust) {
  requireMacCheck();
  if (makeRoom(BUILD_BYTES.release + RESERVE)) process.stdout.write('deleted the kept build\n');
  const fs = statfsSync(root);
  const problem = diskProblem(fs.bavail * fs.bsize, BUILD_BYTES.release);
  if (problem !== '') throw new Error(problem);
}
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });

/** VERSION or BUILD_HASH inside a tarball, '' when it has none. */
function fileIn(tarball: string, name: 'VERSION' | 'BUILD_HASH'): string {
  const entry = execFileSync('tar', ['-tzf', tarball])
    .toString()
    .split('\n')
    .find((e) => new RegExp(`^captain-[^/]+/${name}$`).test(e));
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
    head,
  );
  if (problems.length > 0)
    throw new Error(`refusing to sign CI run ${values['from-run']}: ${problems.join('; ')}`);
  const ci = join(out, 'ci');
  execFileSync('gh', ['run', 'download', values['from-run'], '-R', RELEASE_REPO, '-D', ci], {
    stdio: 'inherit',
  });
  for (const artifact of readdirSync(ci)) {
    // Artifacts are named captain-<os>-<arch>; each holds one captain-<hash>-<os>-<arch>.tar.gz.
    const m = /^captain-linux-(arm64|x64)$/.exec(artifact);
    if (m === null) continue;
    const built = readdirSync(join(ci, artifact)).find((f) => f.endsWith('.tar.gz'));
    if (!built?.startsWith(`captain-${head.slice(0, 12)}-`))
      throw new Error(
        `${artifact} was not built from HEAD ${head.slice(0, 12)} (${built ?? 'empty'})`,
      );
    // The signed VERSION is what self-update trusts: run "Release build" with version=<tag>.
    const inside = fileIn(join(ci, artifact, built), 'VERSION');
    if (inside !== tag)
      throw new Error(
        `${artifact} carries VERSION '${inside}', not ${tag}: rebuild with version=${tag}`,
      );
    tarballs.push(take(join(ci, artifact), `${artifact}.tar.gz`));
  }
  rmSync(ci, { recursive: true, force: true });
  if (tarballs.length === 0) throw new Error(`run ${values['from-run']} has no Linux tarball`);
}
if (rust) {
  // The browser UI inside the tarball is built from this checkout's node_modules.
  execFileSync('corepack', ['pnpm', 'install', '--frozen-lockfile'], {
    cwd: root,
    stdio: 'inherit',
  });
  for (const [target, asset] of [
    ['aarch64-apple-darwin', 'captain-darwin-arm64.tar.gz'],
    ['x86_64-apple-darwin', 'captain-darwin-x64.tar.gz'],
  ] as const) {
    const stage = join(out, `build-${target}`);
    node('scripts/release/build-rust.ts', '--out', stage, '--target', target, '--version', tag);
    const tarball = take(stage, asset);
    tarballs.push(tarball);
    rmSync(stage, { recursive: true, force: true });
    // Before the key touches it; the other architecture does not run here.
    if (target.startsWith(process.arch === 'arm64' ? 'aarch64' : 'x86_64'))
      execFileSync('sh', ['scripts/release/check-install.sh', tarball], {
        cwd: root,
        env: cleanEnv(process.env),
        stdio: 'inherit',
      });
  }
  if (values['from-run'] === undefined)
    process.stdout.write(
      'no Linux tarball: use --from-run with a "Release build" CI run for one\n',
    );
} else {
  for (const arch of ['arm64', 'x64']) {
    const stage = join(out, `build-${arch}`);
    node('scripts/release/build.ts', '--out', stage, '--arch', arch);
    tarballs.push(take(stage, `captain-darwin-${arch}.tar.gz`));
    rmSync(stage, { recursive: true, force: true });
  }
}
if (tarballs.length === 0) throw new Error('nothing to release');
// Everything worth keeping is in the tarballs; the next release compiles another commit.
if (rust) rmSync(join(root, 'rust', 'target', 'release-tarball'), { recursive: true, force: true });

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

if (values.publish) publish(assets);

/** The commit passed the whole macOS check here (its status on GitHub), or passes it now. */
function requireMacCheck(): void {
  const statuses = JSON.parse(
    execFileSync('gh', [
      'api',
      `repos/${RELEASE_REPO}/commits/${head}/status?per_page=100`,
    ]).toString(),
  ) as unknown;
  if (macCheckPassed(statuses)) return;
  process.stdout.write(
    `${head} has no green ${STATUS.full} status: running the macOS check first\n`,
  );
  node('scripts/mac/check.ts', head, '--full');
}

function publish(files: string[]): void {
  if (tag === undefined) return;
  execFileSync(
    'gh',
    [
      'release',
      'create',
      tag,
      ...files,
      // The tag names the commit that was built, not whatever main is by now.
      '--target',
      head,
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
