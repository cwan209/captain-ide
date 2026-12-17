import Database from 'better-sqlite3';
import { CaptainError } from '@captain/protocol';
import { backupBeforeMigrate, type BackupInfo } from './backup.ts';
import { migrate, schemaVersion } from './migrate.ts';
import { MIGRATIONS, type Migration } from './migrations/index.ts';
import type { Db } from './types.ts';

export type { Db } from './types.ts';

export interface OpenDbOptions {
  /**
   * Where to copy an existing database before migrations change it (§7.2 step 1). Without it no
   * copy is made (tests, `:memory:`).
   */
  backupsDir?: string;
  /** Told about the copy, so the daemon can log where it went. */
  onBackup?: (info: BackupInfo) => void;
  now?: Date;
  migrations?: readonly Migration[];
}

/**
 * Open (or create) the database and bring its schema up to date. `:memory:` is for tests.
 * The daemon is the only process that opens the file (§3), so WAL plus a short busy timeout is
 * enough; the timeout only covers the online backup and external read-only tools.
 */
export function openDb(path: string, opts: OpenDbOptions = {}): Db {
  const db = new Database(path);
  try {
    db.pragma('journal_mode = WAL');
    db.pragma('synchronous = NORMAL');
    db.pragma('foreign_keys = ON');
    db.pragma('busy_timeout = 2000');
    const migrations = opts.migrations ?? MIGRATIONS;
    const from = schemaVersion(db);
    const latest = migrations.at(-1)?.version ?? 0;
    // Version 0 is a new file: nothing to lose. A newer schema is refused by migrate below.
    if (opts.backupsDir !== undefined && from > 0 && from < latest) {
      const info = backupBeforeMigrate(db, opts.backupsDir, from, {
        ...(opts.now === undefined ? {} : { now: opts.now }),
      });
      opts.onBackup?.(info);
    }
    try {
      migrate(db, migrations);
    } catch (err) {
      if (
        err instanceof CaptainError &&
        err.code === 'version_mismatch' &&
        opts.backupsDir !== undefined
      ) {
        throw new CaptainError(
          'version_mismatch',
          err.message,
          `upgrade captain, or stop it and restore a backup made by this version from ${opts.backupsDir} (docs/TECH_DESIGN.md §5.7)`,
        );
      }
      throw err;
    }
    return db;
  } catch (err) {
    db.close();
    throw err;
  }
}
