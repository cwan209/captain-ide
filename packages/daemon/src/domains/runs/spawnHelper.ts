import { chmodSync, existsSync, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';

/**
 * node-pty's macOS `spawn-helper` sometimes arrives without its exec bit (spike §10): npm and some
 * mirrors drop it, and a locked-down machine may install with `ignore-scripts`, so the root
 * postinstall's chmod never runs. Every pty spawn then fails with "posix_spawnp failed". The
 * daemon repairs it itself before the first spawn, so the fix does not depend on how it was
 * installed.
 */
export type SpawnHelperCheck =
  | { state: 'ok' | 'not_needed' }
  | { state: 'fixed'; path: string }
  | { state: 'missing'; tried: readonly string[] }
  | { state: 'unfixable'; path: string; error: string };

/** Where node-pty 1.x keeps the helper: its prebuild for this machine, or a local build. */
export function spawnHelperCandidates(ptyDir: string, arch: string): string[] {
  return [
    join(ptyDir, 'prebuilds', `darwin-${arch}`, 'spawn-helper'),
    join(ptyDir, 'build', 'Release', 'spawn-helper'),
  ];
}

export function ensureSpawnHelper(
  ptyDir: string,
  platform: NodeJS.Platform = process.platform,
  arch: string = process.arch,
): SpawnHelperCheck {
  if (platform !== 'darwin') return { state: 'not_needed' };
  const tried = spawnHelperCandidates(ptyDir, arch);
  const path = tried.find((p) => existsSync(p));
  if (path === undefined) return { state: 'missing', tried };
  if ((statSync(path).mode & 0o111) !== 0) return { state: 'ok' };
  try {
    chmodSync(path, 0o755);
    return { state: 'fixed', path };
  } catch (err) {
    return { state: 'unfixable', path, error: err instanceof Error ? err.message : String(err) };
  }
}

/** node-pty's package directory, found the way the daemon's own import finds it. */
export function nodePtyDir(): string {
  const require = createRequire(import.meta.url);
  // node-pty's main is lib/index.js; its package root is one level up.
  return dirname(dirname(require.resolve('node-pty')));
}
