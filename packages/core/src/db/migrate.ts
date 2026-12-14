import { CaptainError } from '@captain/protocol';
import { MIGRATIONS, type Migration } from './migrations/index.ts';
import type { Db } from './types.ts';

export function schemaVersion(db: Db): number {
  const v: unknown = db.pragma('user_version', { simple: true });
  if (typeof v !== 'number') throw new Error('PRAGMA user_version did not return a number');
  return v;
}

/**
 * Apply pending migrations, each in its own transaction together with the version bump, so a crash
 * leaves the schema at a whole version. A database newer than this build is refused rather than
 * guessed at: an old daemon writing to a newer schema could corrupt it.
 */
export function migrate(
  db: Db,
  migrations: readonly Migration[] = MIGRATIONS,
): { from: number; to: number } {
  const from = schemaVersion(db);
  const latest = migrations.at(-1)?.version ?? 0;
  if (from > latest) {
    throw new CaptainError(
      'version_mismatch',
      `database schema is v${from}, this build knows up to v${latest}`,
      'upgrade captain, or restore a backup made by this version',
    );
  }
  for (const m of migrations) {
    if (m.version <= from) continue;
    db.transaction(() => {
      db.exec(m.sql);
      db.pragma(`user_version = ${m.version}`);
    })();
  }
  return { from, to: Math.max(from, latest) };
}
