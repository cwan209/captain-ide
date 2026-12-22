// The build check.ts keeps between checks, which saves the next one most of its compiling. It goes
// only when the disk runs short (Luke 12/22). Other jobs that need room on this Mac ask for it here:
//
//   node scripts/mac/kept-build.ts 23         # delete the kept build unless 23 GB are free
import { execFileSync } from 'node:child_process';
import { existsSync, renameSync, rmSync, statfsSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { listRuns } from '../../test/runs/runs.ts';

/** Where check.ts checks commits out unless told otherwise. */
export const CHECK_DIR = join(homedir(), 'repos', 'captain-mac-check');

export const buildIn = (checkout: string) => join(checkout, 'rust', 'target');

export function freeBytes(): number {
  const fs = statfsSync(homedir());
  return fs.bavail * fs.bsize;
}

/** What the build in `checkout` takes on the disk, 0 without one. */
export function buildBytes(checkout: string): number {
  const build = buildIn(checkout);
  if (!existsSync(build)) return 0;
  const kb = Number.parseInt(execFileSync('du', ['-sk', build], { encoding: 'utf8' }), 10);
  return kb * 1024;
}

export function dropBuild(checkout: string): void {
  const build = buildIn(checkout);
  const going = `${build}.deleting`;
  rmSync(going, { recursive: true, force: true });
  if (!existsSync(build)) return;
  // Out of the way in one step: a check that starts meanwhile finds no build, never half of one.
  renameSync(build, going);
  rmSync(going, { recursive: true, force: true });
}

/** A check uses the kept build for as long as it holds the `mac-check` lock. */
export function checkRuns(root?: string): boolean {
  return listRuns(root).some((r) => r.slot === 'mac-check' && r.alive);
}

/** Delete the kept build if fewer than `need` bytes are free and no check uses it; whether it did. */
export function makeRoom(
  need: number,
  o: { checkout?: string; root?: string; free?: number } = {},
): boolean {
  const checkout = o.checkout ?? CHECK_DIR;
  if ((o.free ?? freeBytes()) >= need || !existsSync(buildIn(checkout)) || checkRuns(o.root))
    return false;
  dropBuild(checkout);
  return true;
}

if (import.meta.main) {
  const gb = Number(process.argv[2]);
  if (!(gb > 0)) throw new Error('usage: kept-build.ts <GB that must be free>');
  if (makeRoom(gb * 1e9)) process.stdout.write('deleted the kept build of the Mac check\n');
}
