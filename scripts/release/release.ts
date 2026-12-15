// Make a release (TECH_DESIGN §7.8) on the machine that holds the offline signing key:
//
//   node scripts/release/release.ts --tag v0.1.0            # build + sign into dist/release/<tag>/
//   node scripts/release/release.ts --tag v0.1.0 --publish  # …and create the GitHub release
//
// Assets use stable names (captain-darwin-arm64.tar.gz, .sig) so install.sh can fetch
// releases/latest/download/<name>; install.sh itself is attached too.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const root = resolve(import.meta.dirname, '../..');
const { values } = parseArgs({
  options: {
    tag: { type: 'string' },
    publish: { type: 'boolean', default: false },
    key: { type: 'string' },
  },
});
const tag = values.tag;
if (tag === undefined || !/^v\d+\.\d+\.\d+(-[\w.]+)?$/.test(tag)) throw new Error('--tag vX.Y.Z');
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

const assets: string[] = [];
for (const arch of ['arm64', 'x64']) {
  const stage = join(out, `build-${arch}`);
  node('scripts/release/build.ts', '--out', stage, '--arch', arch);
  const built = readdirSync(stage).find((f) => f.endsWith('.tar.gz'));
  if (built === undefined) throw new Error(`no tarball for ${arch}`);
  const asset = join(out, `captain-darwin-${arch}.tar.gz`);
  copyFileSync(join(stage, built), asset);
  rmSync(stage, { recursive: true, force: true });
  node(
    'scripts/release/sign.ts',
    'sign',
    asset,
    ...(values.key === undefined ? [] : ['--key', values.key]),
  );
  assets.push(asset, `${asset}.sig`);
}
copyFileSync(join(root, 'scripts', 'install.sh'), join(out, 'install.sh'));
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
      '--title',
      `Captain ${tag}`,
      '--notes',
      'Install: see docs/TECH_DESIGN.md §7.8.',
      // v0.1.0-pre.2 and the like; install.sh and self-update still find them (newest stable first).
      ...(tag.includes('-') ? ['--prerelease'] : []),
    ],
    { cwd: root, stdio: 'inherit' },
  );
}
