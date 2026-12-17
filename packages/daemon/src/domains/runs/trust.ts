import { randomBytes } from 'node:crypto';
import { lstat, mkdir, readdir, readFile, realpath, rename, rm, writeFile } from 'node:fs/promises';
import { basename, dirname, join, relative, isAbsolute } from 'node:path';
import type { Logger } from '../../log.ts';

export type TrustState = 'trusted' | 'untrusted' | 'unknown';

/**
 * Has the person accepted Claude's workspace trust dialog for `dir`? The file is undocumented, so
 * anything unexpected is `unknown` and the screen probe is the safety net (spike §8).
 */
export async function claudeTrust(dir: string, home: string): Promise<TrustState> {
  let config: unknown;
  try {
    config = JSON.parse(await readFile(join(home, '.claude.json'), 'utf8'));
  } catch {
    return 'unknown';
  }
  const projects = projectsOf(config);
  if (projects === null) return 'unknown';
  for (const path of await candidates(dir)) {
    if (isAccepted(projects[path])) return 'trusted';
  }
  return 'untrusted';
}

/** Is `dir` one Captain made itself (a worktree under its home)? Only those may be trusted for the person. */
export function isCaptainOwned(dir: string, ownedRoot: string): boolean {
  const rel = relative(ownedRoot, dir);
  return rel !== '' && !rel.startsWith('..') && !isAbsolute(rel);
}

export type GrantResult =
  { granted: true; backup: string | null } | { granted: false; reason: string };

export interface GrantOptions {
  /** The person's home, where Claude keeps .claude.json. */
  home: string;
  /** Where the copy taken before each write goes (~/.captain/backups). */
  backupDir: string;
  log: Logger;
  /** Backups kept; older ones are pruned. */
  keepBackups?: number;
}

const FILE = '.claude.json';
const BACKUP_PREFIX = 'claude.json.';

/**
 * Record Claude's workspace trust for directories Captain created (Luke, 12/14: allowed for
 * Captain's own worktrees only). The caller decides whether each dir is Captain's own; this
 * function only writes. Several dirs go in one write: every write races Claude's own (§8.2), so a
 * tree's worktrees are trusted together, before its agents start, rather than one per spawn.
 */
export async function grantClaudeTrust(
  dirs: string | readonly string[],
  opts: GrantOptions,
): Promise<GrantResult> {
  const wanted = await Promise.all((typeof dirs === 'string' ? [dirs] : dirs).map(trustKeys));
  const written: string[] = [];
  const r = await editClaudeConfig(opts, (projects) => {
    written.length = 0;
    let next: Record<string, unknown> | null = null;
    for (const keys of wanted) {
      if (keys.some((k) => isAccepted(projects[k]))) continue;
      // Claude keys projects by the resolved working directory.
      const key = keys[keys.length - 1];
      if (key === undefined) continue;
      next ??= { ...projects };
      const entry = projects[key];
      next[key] = {
        ...(typeof entry === 'object' && entry !== null ? entry : {}),
        hasTrustDialogAccepted: true,
      };
      written.push(key);
    }
    return next;
  });
  if (r.granted && r.backup !== null) {
    opts.log.info('workspace trust written to ~/.claude.json', { dirs: written, backup: r.backup });
  }
  return r;
}

/**
 * Drop Claude's project entry for a worktree Captain removed (§5.9, §8.2), so ~/.claude.json does
 * not keep trust for a path a later directory could reuse. Same careful write as the grant. The
 * directory is already gone, so its realpath is rebuilt from the parent's.
 */
export async function revokeClaudeTrust(dir: string, opts: GrantOptions): Promise<GrantResult> {
  const keys = new Set([dir]);
  try {
    keys.add(join(await realpath(dirname(dir)), basename(dir)));
  } catch {
    /* parent gone too: only the path as given */
  }
  const r = await editClaudeConfig(opts, (projects) => {
    const present = [...keys].filter((k) => k in projects);
    if (present.length === 0) return null;
    return Object.fromEntries(Object.entries(projects).filter(([k]) => !keys.has(k)));
  });
  if (r.granted && r.backup !== null) {
    opts.log.info('workspace trust removed from ~/.claude.json', { dir, backup: r.backup });
  }
  return r;
}

/**
 * Read ~/.claude.json, let `edit` return new `projects` (or null: nothing to do), write it back.
 * Claude rewrites this file itself, so the write is careful:
 * - never creates the file, never writes through a symlink, keeps every other key;
 * - copies the file to backupDir first;
 * - writes a temp file next to it and renames it over, after checking the file did not change
 *   since it was read (else re-reads, up to three times).
 */
async function editClaudeConfig(
  opts: GrantOptions,
  edit: (projects: Record<string, unknown>) => Record<string, unknown> | null,
): Promise<GrantResult> {
  const path = join(opts.home, FILE);
  for (let attempt = 0; attempt < 3; attempt++) {
    let st;
    try {
      st = await lstat(path);
    } catch {
      return { granted: false, reason: `${path} does not exist (Claude Code has never run)` };
    }
    if (st.isSymbolicLink() || !st.isFile()) {
      return { granted: false, reason: `${path} is not a regular file; not writing through it` };
    }
    const raw = await readFile(path, 'utf8');
    let config: unknown;
    try {
      config = JSON.parse(raw);
    } catch {
      return { granted: false, reason: `${path} is not valid JSON` };
    }
    if (typeof config !== 'object' || config === null || Array.isArray(config)) {
      return { granted: false, reason: `${path} is not a JSON object` };
    }
    const obj = config as Record<string, unknown>;
    const existing = obj['projects'];
    if (existing !== undefined && projectsOf(obj) === null) {
      return { granted: false, reason: `${path}: "projects" is not an object` };
    }
    const projects = edit(projectsOf(obj) ?? {});
    if (projects === null) return { granted: true, backup: null };
    const next = { ...obj, projects };

    const backup = await writeBackup(raw, opts);
    const tmp = join(dirname(path), `${FILE}.captain-${randomBytes(6).toString('hex')}.tmp`);
    await writeFile(tmp, `${JSON.stringify(next, null, 2)}\n`, { mode: st.mode & 0o777 });
    if ((await readFile(path, 'utf8')) !== raw) {
      // Claude wrote in between: start over from its version.
      await rm(tmp, { force: true });
      continue;
    }
    await rename(tmp, path);
    return { granted: true, backup };
  }
  return { granted: false, reason: `${path} kept changing while Captain tried to update it` };
}

async function writeBackup(raw: string, opts: GrantOptions): Promise<string> {
  await mkdir(opts.backupDir, { recursive: true, mode: 0o700 });
  const stamp = new Date().toISOString().replace(/[:.]/g, '-');
  const file = join(opts.backupDir, `${BACKUP_PREFIX}${stamp}-${randomBytes(3).toString('hex')}`);
  await writeFile(file, raw, { mode: 0o600 });
  const keep = opts.keepBackups ?? 20;
  const all = (await readdir(opts.backupDir)).filter((n) => n.startsWith(BACKUP_PREFIX)).sort();
  for (const old of all.slice(0, Math.max(0, all.length - keep))) {
    await rm(join(opts.backupDir, old), { force: true });
  }
  return file;
}

function projectsOf(config: unknown): Record<string, unknown> | null {
  if (typeof config !== 'object' || config === null) return null;
  const projects = (config as Record<string, unknown>)['projects'];
  if (typeof projects !== 'object' || projects === null || Array.isArray(projects)) return null;
  return projects as Record<string, unknown>;
}

function isAccepted(entry: unknown): boolean {
  return (
    typeof entry === 'object' &&
    entry !== null &&
    (entry as Record<string, unknown>)['hasTrustDialogAccepted'] === true
  );
}

/** The path as given and, last, its realpath (what Claude records). */
async function candidates(dir: string): Promise<string[]> {
  const out = [dir];
  try {
    const real = await realpath(dir);
    if (real !== dir) out.push(real);
  } catch {
    /* the worktree may not exist yet in tests */
  }
  return out;
}

/**
 * candidates(), for a directory that may not exist yet (a worktree trusted before it is made): its
 * realpath is then the parent's realpath plus its name, which is what Claude will record.
 */
async function trustKeys(dir: string): Promise<string[]> {
  const out = await candidates(dir);
  if (out.length > 1) return out;
  try {
    await lstat(dir);
    return out;
  } catch {
    /* not made yet */
  }
  try {
    const real = join(await realpath(dirname(dir)), basename(dir));
    if (real !== dir) out.push(real);
  } catch {
    /* parent missing too: the path as given */
  }
  return out;
}
