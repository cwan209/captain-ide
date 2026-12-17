import { lstat, realpath, stat } from 'node:fs/promises';
import { isAbsolute, join, posix, relative, sep } from 'node:path';
import { CaptainError } from '@captain/protocol';

/**
 * A caller's path, made relative and safe to join to a root: no absolute paths, no `..`, no NUL.
 * Links are checked separately (inside()), once the file is known to exist.
 */
export function cleanRel(input: string): string {
  if (input.includes('\0') || isAbsolute(input) || input.startsWith('\\')) {
    throw new CaptainError('validation', `path must be relative to the worktree: ${input}`);
  }
  const norm = posix.normalize(input.replaceAll('\\', '/')).replace(/\/+$/, '');
  if (norm === '' || norm === '.' || norm === '..' || norm.startsWith('../')) {
    throw new CaptainError('validation', `path leaves the worktree: ${input}`);
  }
  return norm;
}

/**
 * The real path of `rel` under `root`, refused if a link leads it out of the root. The agent owns
 * the worktree, so a link to ~/.ssh would otherwise read the person's keys for any caller.
 */
export async function inside(root: string, rel: string): Promise<string> {
  const realRoot = await realpath(root);
  let real: string;
  try {
    real = await realpath(join(root, rel));
  } catch {
    // Missing: refuse the same way as a link out when any part of the path is a link, so a
    // dangling link can't tell a caller whether a path outside the worktree exists.
    let dir = root;
    for (const part of rel.split('/')) {
      dir = join(dir, part);
      const st = await lstat(dir).catch(() => null);
      if (st === null) break;
      if (st.isSymbolicLink())
        throw new CaptainError('forbidden', `path leaves the worktree: ${rel}`);
    }
    throw new CaptainError('not_found', `no such file: ${rel}`);
  }
  const r = relative(realRoot, real);
  if (r === '' || r.startsWith(`..${sep}`) || r === '..' || isAbsolute(r)) {
    throw new CaptainError('forbidden', `path leaves the worktree: ${rel}`);
  }
  return real;
}

export async function isFile(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isFile();
  } catch {
    return false;
  }
}

/** git's own test: a NUL in the first 8000 bytes. */
export function looksBinary(buf: Uint8Array | string): boolean {
  const head = buf.slice(0, 8000);
  return typeof head === 'string' ? head.includes('\0') : head.includes(0);
}
