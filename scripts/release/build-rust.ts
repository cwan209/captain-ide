// Build the v2 install tarball (docs/proposals/V2-RUST.md §7, R7): the single Rust `capi` (the
// daemon is `capi daemon run`), the browser UI next to it,
// install.sh, and BUILD_HASH. No Node and no native modules: the tarball runs on its own.
//
//   node scripts/release/build-rust.ts [--out dist/release] [--target <rust triple>] [--no-ui]
//                                      [--no-desktop] [--version <tag> | --test-app]
//
// Output: <out>/captain-<hash>-<os>-<arch>.tar.gz and its .sha256. Sign it separately with
// scripts/release/sign.ts on the machine that holds the offline key. The build hash is compiled
// into the binary (CAPTAIN_BUILD_HASH at build time), so the CLI, the daemon and the tarball agree.
//
// With --version (release.ts passes the release tag) the tarball carries VERSION; it always carries
// PLATFORM (`darwin-arm64`). Both sit inside the signed bytes, so `capi self-update` trusts them over
// the unsigned release list: it refuses a build older than the installed one, or for another
// platform.
//
// macOS tarballs also carry Captain.app (the GPUI desktop client, rust/crates/captain-desktop/bundle),
// which install.sh puts in ~/Applications. --no-desktop leaves it out (tests that only install the CLI).
//
// --test-app: Captain.app gets its own bundle identifier (package.sh). Use it for every build that is
// started on a Mac where someone uses Captain; it is no release build, so it goes with no --version.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  chmodSync,
  cpSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    out: { type: 'string', default: join(root, 'dist', 'release') },
    target: { type: 'string' },
    // The black-box install test does not need the UI and should not wait for a Vite build.
    'no-ui': { type: 'boolean', default: false },
    // GPUI builds only on macOS and takes minutes; the CLI install tests do not need the app.
    'no-desktop': { type: 'boolean', default: false },
    version: { type: 'string' },
    'test-app': { type: 'boolean', default: false },
  },
});
// Semver with a `v`: what `capi self-update` compares (its tags pass install.sh's [A-Za-z0-9._-]).
const VERSION_TAG = /^v\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/;
if (values.version !== undefined && !VERSION_TAG.test(values.version))
  throw new Error(`--version ${values.version}: expected vX.Y.Z or vX.Y.Z-pre.N`);
if (values.version !== undefined && values['test-app'])
  throw new Error('--test-app is for test builds: a release has the real bundle identifier');
const outDir = resolve(values.out);

/** Rust target triple → the os/arch in asset names (captain-darwin-arm64.tar.gz). */
const TARGETS: Record<string, { os: 'darwin' | 'linux'; arch: 'arm64' | 'x64' }> = {
  'aarch64-apple-darwin': { os: 'darwin', arch: 'arm64' },
  'x86_64-apple-darwin': { os: 'darwin', arch: 'x64' },
  'x86_64-unknown-linux-gnu': { os: 'linux', arch: 'x64' },
  'aarch64-unknown-linux-gnu': { os: 'linux', arch: 'arm64' },
};
function hostTarget(): string {
  const os = process.platform === 'darwin' ? 'apple-darwin' : 'unknown-linux-gnu';
  const cpu = process.arch === 'arm64' ? 'aarch64' : 'x86_64';
  return `${cpu}-${os}`;
}
const target = values.target ?? hostTarget();
const plat = TARGETS[target];
if (plat === undefined) throw new Error(`unsupported target ${target}`);

const git = (...args: string[]) => execFileSync('git', args, { cwd: root }).toString().trim();
const dirty = git('status', '--porcelain', '--untracked-files=no') !== '';
const hash = `${git('rev-parse', '--short=12', 'HEAD')}${dirty ? '-dirty' : ''}`;
const name = `captain-${hash}-${plat.os}-${plat.arch}`;
const stage = join(outDir, name);
rmSync(stage, { recursive: true, force: true });
mkdirSync(join(stage, 'bin'), { recursive: true });

// Its own target dir, so a release build never reuses objects compiled with another build hash
// and the debug build the black-box suite uses stays untouched.
const targetDir = join(root, 'rust', 'target', 'release-tarball');
// The binaries are public and built on Luke's Mac: panic locations and the C parts' __FILE__ would
// name the home directory, and with it the person. rustc takes the last prefix that matches.
const mapped = [
  [homedir(), '/build'],
  [root, '/captain'],
] as const;
const desktop = plat.os === 'darwin' && !values['no-desktop'];
const crates = ['-p', 'captain-cli', ...(desktop ? ['-p', 'captain-desktop'] : [])];
execFileSync('cargo', ['build', '--release', '--locked', ...crates, '--target', target], {
  cwd: join(root, 'rust'),
  stdio: ['ignore', 'inherit', 'inherit'],
  env: {
    ...process.env,
    CAPTAIN_BUILD_HASH: hash,
    CARGO_TARGET_DIR: targetDir,
    CARGO_PROFILE_RELEASE_STRIP: 'symbols',
    CARGO_ENCODED_RUSTFLAGS: mapped.map(([a, b]) => `--remap-path-prefix=${a}=${b}`).join('\x1f'),
    CFLAGS: mapped.map(([a, b]) => `-ffile-prefix-map=${a}=${b}`).join(' '),
    CXXFLAGS: mapped.map(([a, b]) => `-ffile-prefix-map=${a}=${b}`).join(' '),
  },
});
for (const crate of ['capi', ...(desktop ? ['captain-desktop'] : [])]) {
  const built = readFileSync(join(targetDir, target, 'release', crate));
  for (const [path] of mapped)
    if (built.includes(path)) throw new Error(`${crate} contains the build path ${path}`);
}
const bin = join(stage, 'bin', 'capi');
cpSync(join(targetDir, target, 'release', 'capi'), bin);
chmodSync(bin, 0o755);

if (desktop) {
  const bundle = join(root, 'rust', 'crates', 'captain-desktop', 'bundle', 'package.sh');
  const args = ['--bin', join(targetDir, target, 'release', 'captain-desktop')];
  args.push('--out', stage, '--hash', hash);
  if (values.version !== undefined) args.push('--version', values.version);
  if (values['test-app']) args.push('--test-app');
  execFileSync('sh', [bundle, ...args], { stdio: ['ignore', 'inherit', 'inherit'] });
}

// The browser version (§9.4): the daemon serves `ui/` beside `bin/` (captain-daemon config.rs).
if (!values['no-ui']) {
  execFileSync('corepack', ['pnpm', '--filter', '@captain/ui', 'build:web'], {
    cwd: root,
    stdio: ['ignore', 'inherit', 'inherit'],
  });
  cpSync(join(root, 'packages', 'ui', 'dist-web'), join(stage, 'ui'), { recursive: true });
}

writeFileSync(join(stage, 'BUILD_HASH'), `${hash}\n`);
writeFileSync(join(stage, 'PLATFORM'), `${plat.os}-${plat.arch}\n`);
// The newest database schema this build opens: self-update refuses a build too old for the home's.
const schema = Math.max(
  ...readdirSync(join(root, 'rust/crates/captain-core/migrations')).map((f) => parseInt(f, 10)),
);
writeFileSync(join(stage, 'SCHEMA'), `${String(schema)}\n`);
if (values.version !== undefined) writeFileSync(join(stage, 'VERSION'), `${values.version}\n`);
// `self-update` runs the install.sh inside the tarball it has just verified, so an update and a
// fresh install take the same steps, and the script is covered by the signature.
cpSync(join(root, 'scripts', 'install.sh'), join(stage, 'install.sh'));
chmodSync(join(stage, 'install.sh'), 0o755);

mkdirSync(outDir, { recursive: true });
const tarball = join(outDir, `${name}.tar.gz`);
execFileSync(
  'tar',
  // Nor does the archive name who built it. (bsdtar on macOS, GNU tar on Linux.)
  [
    ...(process.platform === 'darwin'
      ? ['--uid', '0', '--gid', '0', '--uname', 'root', '--gname', 'wheel']
      : ['--owner=0', '--group=0']),
    ...['-czf', tarball, name],
  ],
  { cwd: outDir, env: { ...process.env, COPYFILE_DISABLE: '1' } },
);
rmSync(stage, { recursive: true, force: true });
const sha = createHash('sha256').update(readFileSync(tarball)).digest('hex');
writeFileSync(`${tarball}.sha256`, `${sha}  ${name}.tar.gz\n`);
process.stdout.write(
  `${tarball}\n${sha}\n${String(Math.round(statSync(tarball).size / 1024))} KiB\n`,
);
