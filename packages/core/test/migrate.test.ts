import { CaptainError } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { MIGRATIONS, migrate, openDb, schemaVersion } from '../src/index.ts';

describe('migrations', () => {
  test('a fresh database ends at the latest version, and migrating again is a no-op', () => {
    const db = openDb(':memory:');
    const latest = MIGRATIONS.at(-1)?.version;
    expect(schemaVersion(db)).toBe(latest);
    expect(migrate(db)).toEqual({ from: latest, to: latest });
  });

  test('versions are 1..n with no gaps', () => {
    expect(MIGRATIONS.map((m) => m.version)).toEqual(MIGRATIONS.map((_, i) => i + 1));
  });

  test('a database from a newer build is refused, not guessed at', () => {
    const db = openDb(':memory:');
    db.pragma('user_version = 999');
    expect(() => migrate(db)).toThrow(CaptainError);
  });

  test('a failing migration leaves the previous version intact', () => {
    const db = openDb(':memory:');
    const v = schemaVersion(db);
    const broken = [
      ...MIGRATIONS,
      { version: v + 1, name: 'broken', sql: 'CREATE TABLE x (a); SELEC nonsense;' },
    ];
    expect(() => migrate(db, broken)).toThrow();
    expect(schemaVersion(db)).toBe(v);
    expect(db.prepare("SELECT name FROM sqlite_master WHERE name = 'x'").get()).toBeUndefined();
  });
});
