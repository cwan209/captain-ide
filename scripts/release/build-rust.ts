// Build the v2 install tarball (docs/proposals/V2-RUST.md §7, R7): the single Rust `capi` (the
// daemon is `capi daemon run`, the TUI and its mux are the same binary), the browser UI next to it,
// install.sh, and BUILD_HASH. No Node and no native modules: the tarball runs on its own.
//
//   node scripts/release/build-rust.ts [--out dist/release] [--target <rust triple>] [--no-ui]
//                                      [--version <tag>]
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
// `scripts/release/build.ts` still builds the frozen TS tarball.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  chmodSync,
  cpSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    out: { type: 'string', default: join(root, 'dist', 'release') },
    target: { type: 'string' },
    // The black-box install test does not need the UI and should not wait for a Vite build.
    'no-ui': { type: 'boolean', default: false },
    version: { type: 'string' },
  },
});
// Semver with a `v`: what `capi self-update` compares (its tags pass install.sh's [A-Za-z0-9._-]).
const VERSION_TAG = /^v\d+\.\d+\.\d+(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$/;
if (values.version !== undefined && !VERSION_TAG.test(values.version))
  throw new Error(`--version ${values.version}: expected vX.Y.Z or vX.Y.Z-pre.N`);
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
execFileSync('cargo', ['build', '--release', '--locked', '-p', 'captain-cli', '--target', target], {
  cwd: join(root, 'rust'),
  stdio: ['ignore', 'inherit', 'inherit'],
  env: {
    ...process.env,
    CAPTAIN_BUILD_HASH: hash,
    CARGO_TARGET_DIR: targetDir,
    CARGO_PROFILE_RELEASE_STRIP: 'symbols',
  },
});
const bin = join(stage, 'bin', 'capi');
cpSync(join(targetDir, target, 'release', 'capi'), bin);
chmodSync(bin, 0o755);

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
if (values.version !== undefined) writeFileSync(join(stage, 'VERSION'), `${values.version}\n`);
// `self-update` runs the install.sh inside the tarball it has just verified, so an update and a
// fresh install take the same steps, and the script is covered by the signature.
cpSync(join(root, 'scripts', 'install.sh'), join(stage, 'install.sh'));
chmodSync(join(stage, 'install.sh'), 0o755);

mkdirSync(outDir, { recursive: true });
const tarball = join(outDir, `${name}.tar.gz`);
execFileSync(
  'tar',
  ['-czf', tarball, ...(process.platform === 'darwin' ? [] : ['--owner=0', '--group=0']), name],
  { cwd: outDir, env: { ...process.env, COPYFILE_DISABLE: '1' } },
);
rmSync(stage, { recursive: true, force: true });
const sha = createHash('sha256').update(readFileSync(tarball)).digest('hex');
writeFileSync(`${tarball}.sha256`, `${sha}  ${name}.tar.gz\n`);
process.stdout.write(
  `${tarball}\n${sha}\n${String(Math.round(statSync(tarball).size / 1024))} KiB\n`,
);
