// Build the install tarball (TECH_DESIGN §4.9, §7.8): captaind and the capi CLI bundled by esbuild, plus the
// two native modules as N-API prebuilds, so one tarball works with any Node 22 of its arch, and the
// browser UI.
//
//   node scripts/release/build.ts [--out dist/release] [--arch arm64|x64]
//
// Output: <out>/captain-<hash>-<platform>-<arch>.tar.gz and its .sha256. Sign it separately with
// scripts/release/sign.ts on the machine that holds the offline key.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { build } from 'esbuild';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    out: { type: 'string', default: join(root, 'dist', 'release') },
    // The bundles are arch-neutral and both native modules ship prebuilds, so one Mac builds both.
    arch: { type: 'string', default: process.arch },
  },
});
const outDir = resolve(values.out);

const platform = process.platform;
const arch = values.arch;
if (arch !== 'arm64' && arch !== 'x64') throw new Error(`unsupported arch ${arch}`);
if (platform !== 'darwin' && platform !== 'linux') throw new Error(`unsupported ${platform}`);

const git = (...args: string[]) => execFileSync('git', args, { cwd: root }).toString().trim();
const dirty = git('status', '--porcelain', '--untracked-files=no') !== '';
const hash = `${git('rev-parse', '--short=12', 'HEAD')}${dirty ? '-dirty' : ''}`;
const name = `captain-${hash}-${platform}-${arch}`;
const stage = join(outDir, name);
rmSync(stage, { recursive: true, force: true });
mkdirSync(join(stage, 'bin'), { recursive: true });

const NATIVE = ['better-sqlite3', 'node-pty'] as const;

const common = {
  bundle: true,
  platform: 'node',
  format: 'esm',
  target: 'node22',
  legalComments: 'none',
  logLevel: 'warning',
  external: [...NATIVE] as string[],
  // ESM bundles of CommonJS code still call require() for node builtins.
  banner: {
    js: "import { createRequire as __cr } from 'node:module'; const require = __cr(import.meta.url);",
  },
} as const;
await build({
  ...common,
  entryPoints: [join(root, 'packages/daemon/src/main.ts')],
  outfile: join(stage, 'captaind.mjs'),
});
await build({
  ...common,
  entryPoints: [join(root, 'packages/cli/src/bin.ts')],
  outfile: join(stage, 'capi.mjs'),
  minify: true,
});
// `capi tui` loads this from next to capi.mjs only when asked (packages/cli/src/local/tui.ts).
await build({
  ...common,
  entryPoints: [join(root, 'packages/tui/src/main.ts')],
  outfile: join(stage, 'capi-tui.mjs'),
  minify: true,
});

// Native modules: package.json, lib and this platform's prebuilds only; no sources, no other arches.
const req = createRequire(join(root, 'packages/daemon/package.json'));
const reqCore = createRequire(join(root, 'packages/core/package.json'));
for (const mod of NATIVE) {
  const pkgJson = (mod === 'better-sqlite3' ? reqCore : req).resolve(`${mod}/package.json`);
  const src = dirname(pkgJson);
  const dst = join(stage, 'node_modules', mod);
  mkdirSync(dst, { recursive: true });
  cpSync(pkgJson, join(dst, 'package.json'));
  cpSync(join(src, 'lib'), join(dst, 'lib'), { recursive: true });
  if (mod === 'node-pty') {
    // node-pty ships prebuilds for macOS only; on Linux (CI) it is compiled into build/Release,
    // which its loader tries first.
    const pre = join('prebuilds', `${platform}-${arch}`);
    const native = existsSync(join(src, pre)) ? pre : join('build', 'Release');
    cpSync(join(src, native), join(dst, native), { recursive: true });
    // spawn-helper loses its exec bit in some installs (spike §10).
    if (platform === 'darwin') chmodSync(join(dst, native, 'spawn-helper'), 0o755);
  } else {
    const pre = join('prebuilds', `${platform}-${arch}.node`);
    mkdirSync(join(dst, 'prebuilds'), { recursive: true });
    cpSync(join(src, pre), join(dst, pre));
  }
}

// The browser version's UI (§9.4): captaind serves `ui/` next to itself. Built with the release's
// build hash so the page and the daemon agree.
execFileSync('corepack', ['pnpm', '--filter', '@captain/ui', 'build:web'], {
  cwd: root,
  stdio: 'inherit',
});
cpSync(join(root, 'packages', 'ui', 'dist-web'), join(stage, 'ui'), { recursive: true });

// `capi` inside the tarball. Agents reach it through the daemon's CAPTAIN_CAP_PATH with a scrubbed
// environment, so it finds everything from its own location: install.sh links the pinned Node in as
// `node`; the build hash comes from the tarball, so daemon and CLI always agree (§7.7).
writeFileSync(
  join(stage, 'bin', 'capi'),
  `#!/bin/sh
here=$(cd "$(dirname "$0")/.." && pwd -P)
NODE="$here/node"
[ -x "$NODE" ] || NODE=node
CAPTAIN_BUILD_HASH=$(cat "$here/BUILD_HASH")
: "\${CAPTAIN_DAEMON_ENTRY:=$here/captaind.mjs}"
: "\${CAPTAIN_CAP_PATH:=$here/bin/capi}"
export CAPTAIN_BUILD_HASH CAPTAIN_DAEMON_ENTRY CAPTAIN_CAP_PATH
exec "$NODE" "$here/capi.mjs" "$@"
`,
  { mode: 0o755 },
);
writeFileSync(join(stage, 'BUILD_HASH'), `${hash}\n`);
// `self-update` runs the install.sh inside the tarball it has just verified, so an update and a
// fresh install take the same steps, and the script is covered by the signature.
cpSync(join(root, 'scripts', 'install-ts.sh'), join(stage, 'install.sh'));
chmodSync(join(stage, 'install.sh'), 0o755);

// Deterministic-ish tar: fixed owner, sorted names. The signature covers the bytes, not the build.
mkdirSync(outDir, { recursive: true });
const tarball = join(outDir, `${name}.tar.gz`);
execFileSync(
  'tar',
  ['-czf', tarball, ...(platform === 'darwin' ? [] : ['--owner=0', '--group=0']), name],
  { cwd: outDir, env: { ...process.env, COPYFILE_DISABLE: '1' } },
);
const sha = createHash('sha256').update(readFileSync(tarball)).digest('hex');
writeFileSync(`${tarball}.sha256`, `${sha}  ${name}.tar.gz\n`);
process.stdout.write(
  `${tarball}\n${sha}\n${String(Math.round(statSync(tarball).size / 1024))} KiB\n`,
);
