import Database from 'better-sqlite3';
import { chmodSync, mkdirSync, readdirSync, renameSync, rmSync, statSync } from 'node:fs';
import { join } from 'node:path';
import type { Db } from './types.ts';

/**
 * DB backups (§5.7, §7.2). Two kinds share ~/.captain/backups with other files (claude.json.<time>,
 * §8.2), so everything here works only on names it made itself:
 *
 * - daily: `captain-<stamp>.db`, the online backup the daemon takes once a day (or on request);
 * - premigrate: `captain-v<from>-premigrate-<stamp>.db`, taken before migrations change the schema.
 *
 * `<stamp>` is UTC `YYYYMMDDTHHMMSSZ`, so names sort by time. Each finished file is a plain
 * rollback-journal database: restoring is copying it over captain.db with the daemon stopped.
 */
export type BackupKind = 'daily' | 'premigrate';

export interface BackupInfo {
  path: string;
  kind: BackupKind;
  /** When it was taken (from its name), ISO-8601 UTC. */
  at: string;
  bytes: number;
  /** Schema version the copy holds; only premigrate names record it. */
  schemaVersion: number | null;
}

export const DEFAULT_DAILY_KEEP = 7;
export const DEFAULT_PREMIGRATE_KEEP = 3;

const DAILY = /^captain-(\d{8}T\d{6}Z)\.db$/;
const PREMIGRATE = /^captain-v(\d+)-premigrate-(\d{8}T\d{6}Z)\.db$/;
/** Our own unfinished copies: a crash mid-backup leaves one, the next backup removes it. */
const TEMP = /^\.captain-.*\.db\.tmp$/;

function stamp(at: Date): string {
  return at
    .toISOString()
    .replace(/[-:]/g, '')
    .replace(/\.\d{3}Z$/, 'Z');
}

function stampToIso(s: string): string {
  return `${s.slice(0, 4)}-${s.slice(4, 6)}-${s.slice(6, 8)}T${s.slice(9, 11)}:${s.slice(11, 13)}:${s.slice(13, 15)}.000Z`;
}

/** The backup a file name describes, or null for files that are not ours. */
export function parseBackupName(
  name: string,
): { kind: BackupKind; at: string; schemaVersion: number | null } | null {
  const d = DAILY.exec(name);
  if (d?.[1] !== undefined) return { kind: 'daily', at: stampToIso(d[1]), schemaVersion: null };
  const p = PREMIGRATE.exec(name);
  if (p?.[1] !== undefined && p[2] !== undefined)
    return { kind: 'premigrate', at: stampToIso(p[2]), schemaVersion: Number(p[1]) };
  return null;
}

/** Our backups in `dir`, newest first. A missing directory has none. */
export function listBackups(dir: string): BackupInfo[] {
  let names: string[];
  try {
    names = readdirSync(dir);
  } catch {
    return [];
  }
  const out: BackupInfo[] = [];
  for (const name of names) {
    const parsed = parseBackupName(name);
    if (parsed === null) continue;
    const path = join(dir, name);
    try {
      out.push({ path, ...parsed, bytes: statSync(path).size });
    } catch {
      // Pruned between readdir and stat.
    }
  }
  // Same second: the name breaks the tie so the order is stable.
  return out.sort((a, b) => b.at.localeCompare(a.at) || b.path.localeCompare(a.path));
}

/** Delete all but the newest `keep` backups of one kind; returns the deleted paths. */
export function pruneBackups(dir: string, kind: BackupKind, keep: number): string[] {
  const old = listBackups(dir)
    .filter((b) => b.kind === kind)
    .slice(Math.max(0, keep));
  for (const b of old) rmSync(b.path, { force: true });
  return old.map((b) => b.path);
}

function removeTemps(dir: string): void {
  for (const name of readdirSync(dir))
    if (TEMP.test(name)) rmSync(join(dir, name), { force: true });
}

/**
 * Make the copy a standalone file and prove it is a sound database before it gets its real name.
 * The online backup copies the WAL flag along; DELETE mode leaves no -wal/-shm beside the file.
 */
function verifyCopy(path: string): void {
  const copy = new Database(path);
  try {
    copy.pragma('journal_mode = DELETE');
    const result: unknown = copy.pragma('integrity_check', { simple: true });
    if (result !== 'ok') throw new Error(`backup failed integrity_check: ${String(result)}`);
  } finally {
    copy.close();
  }
}

function finish(tmp: string, path: string, kind: BackupKind, at: Date, v: number | null) {
  verifyCopy(tmp);
  // The copy holds everything the DB does; nobody else on the machine needs to read it.
  chmodSync(tmp, 0o600);
  renameSync(tmp, path);
  return {
    path,
    kind,
    at: stampToIso(stamp(at)),
    bytes: statSync(path).size,
    schemaVersion: v,
  } satisfies BackupInfo;
}

/**
 * Online backup of a live database (§5.7): better-sqlite3 copies `pagesPerStep` pages, then yields
 * to the event loop, so the daemon keeps serving while it runs. Writes through `db` during the copy
 * are picked up by SQLite. The file appears under its final name only once it opens and passes
 * integrity_check; then all but the newest `keep` daily backups are deleted.
 */
export async function backupDb(
  db: Db,
  dir: string,
  opts: { now?: Date; keep?: number; pagesPerStep?: number } = {},
): Promise<{ backup: BackupInfo; pruned: string[] }> {
  const at = opts.now ?? new Date();
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  removeTemps(dir);
  const name = `captain-${stamp(at)}.db`;
  const tmp = join(dir, `.${name}.tmp`);
  const step = opts.pagesPerStep ?? 256;
  try {
    await db.backup(tmp, { progress: () => step });
    const backup = finish(tmp, join(dir, name), 'daily', at, null);
    const pruned = pruneBackups(dir, 'daily', opts.keep ?? DEFAULT_DAILY_KEEP);
    return { backup, pruned };
  } finally {
    rmSync(tmp, { force: true });
  }
}

/**
 * Copy taken just before migrations touch an existing database (§7.2 step 1). Nothing else runs
 * yet, so a blocking `VACUUM INTO` is fine here (and gives a compact, consistent file).
 */
export function backupBeforeMigrate(
  db: Db,
  dir: string,
  fromVersion: number,
  opts: { now?: Date; keep?: number } = {},
): BackupInfo {
  const at = opts.now ?? new Date();
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  removeTemps(dir);
  const name = `captain-v${String(fromVersion)}-premigrate-${stamp(at)}.db`;
  const tmp = join(dir, `.${name}.tmp`);
  try {
    db.prepare('VACUUM INTO ?').run(tmp);
    const info = finish(tmp, join(dir, name), 'premigrate', at, fromVersion);
    pruneBackups(dir, 'premigrate', opts.keep ?? DEFAULT_PREMIGRATE_KEEP);
    return info;
  } finally {
    rmSync(tmp, { force: true });
  }
}
