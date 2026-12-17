import { lstat, readdir, rm } from 'node:fs/promises';
import { dirname, isAbsolute, join, relative, sep } from 'node:path';
import type { CleanupJob } from '@captain/core';
import { keyframeDirOf } from './keyframes.ts';

/**
 * What deleting a run's log removes: the whole run directory (log, keyframes, settings, proc.json)
 * when the log sits directly in runs/<id>/, otherwise only the file, plus its `.kf` keyframe
 * directory when that is under runsDir (§5.3: keyframes go wherever their log goes). Anything
 * outside runsDir is never a directory delete: a corrupt or foreign path must not take a tree with it.
 */
export function removalTarget(
  logPath: string,
  runsDir: string,
): { path: string; dir: boolean; keyframes?: string } {
  if (!isAbsolute(logPath)) return { path: logPath, dir: false };
  const runDir = dirname(logPath);
  const rel = relative(runsDir, runDir);
  const ownDir = rel !== '' && !rel.startsWith('..') && !isAbsolute(rel) && !rel.includes(sep);
  if (ownDir) return { path: runDir, dir: true };
  const inside = !rel.startsWith('..') && !isAbsolute(rel);
  return inside
    ? { path: logPath, dir: false, keyframes: keyframeDirOf(logPath) }
    : { path: logPath, dir: false };
}

/** Bytes a delete would free, for `task.delete`'s preview. Missing paths count 0. */
export async function bytesOf(logPaths: readonly string[], runsDir: string): Promise<number> {
  let total = 0;
  for (const p of logPaths) {
    const t = removalTarget(p, runsDir);
    if (isAbsolute(t.path)) total += await sizeOf(t.path);
    if (t.keyframes !== undefined) total += await sizeOf(t.keyframes);
  }
  return total;
}

async function sizeOf(path: string): Promise<number> {
  try {
    const st = await lstat(path);
    if (!st.isDirectory()) return st.size;
    let total = 0;
    for (const name of await readdir(path)) total += await sizeOf(join(path, name));
    return total;
  } catch {
    return 0;
  }
}

/** Remove every unfinished file item of a cleanup job; the results go back to core (§5.9 step 3). */
export async function purge(
  job: CleanupJob,
  runsDir: string,
): Promise<{ target: string; error?: string }[]> {
  const results: { target: string; error?: string }[] = [];
  for (const item of job.items) {
    if (item.done || item.kind !== 'file') continue;
    const t = removalTarget(item.target, runsDir);
    if (!isAbsolute(t.path)) {
      results.push({ target: item.target, error: 'relative log path; remove it by hand' });
      continue;
    }
    try {
      await rm(t.path, { recursive: t.dir, force: true });
      if (t.keyframes !== undefined) await rm(t.keyframes, { recursive: true, force: true });
      results.push({ target: item.target });
    } catch (err) {
      results.push({
        target: item.target,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }
  return results;
}

/**
 * Run directories no run row accounts for (§5.9 step 4): left by a delete whose cleanup was lost,
 * or by hand. Listed for the person; removal only through system.removeOrphans.
 */
export async function orphanRunDirs(
  runsDir: string,
  known: (id: string) => boolean,
): Promise<string[]> {
  let names: string[];
  try {
    names = await readdir(runsDir);
  } catch {
    return [];
  }
  const out: string[] = [];
  for (const name of names.sort()) {
    const path = join(runsDir, name);
    const st = await lstat(path).catch(() => null);
    if (st?.isDirectory() !== true) continue;
    if (!known(name)) out.push(path);
  }
  return out;
}
