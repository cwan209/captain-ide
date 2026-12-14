import Database from 'better-sqlite3';
import { migrate } from './migrate.ts';
import type { Db } from './types.ts';

export type { Db } from './types.ts';

/**
 * Open (or create) the database and bring its schema up to date. `:memory:` is for tests.
 * The daemon is the only process that opens the file (§3), so WAL plus a short busy timeout is
 * enough; the timeout only covers the online backup and external read-only tools.
 */
export function openDb(path: string): Db {
  const db = new Database(path);
  db.pragma('journal_mode = WAL');
  db.pragma('synchronous = NORMAL');
  db.pragma('foreign_keys = ON');
  db.pragma('busy_timeout = 2000');
  migrate(db);
  return db;
}
