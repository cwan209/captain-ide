import Database from 'better-sqlite3';
import { existsSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CaptainError } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  MIGRATIONS,
  backupDb,
  listBackups,
  openDb,
  parseBackupName,
  pruneBackups,
  schemaVersion,
} from '../src/index.ts';

const dirs: string[] = [];
function tmp(): string {
  const d = mkdtempSync(join(tmpdir(), 'cap-backup-'));
  dirs.push(d);
  return d;
}
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

const count = (path: string, table: string): unknown => {
  const db = new Database(path, { readonly: true });
  try {
    return db.prepare(`SELECT count(*) FROM ${table}`).pluck().get();
  } finally {
    db.close();
  }
};

describe('daily online backup', () => {
  test('copies the data into a standalone file that passes integrity_check', async () => {
    const home = tmp();
    const backups = join(home, 'backups');
    const db = openDb(join(home, 'captain.db'));
    db.exec('CREATE TABLE probe (x TEXT)');
    const insert = db.prepare('INSERT INTO probe VALUES (?)');
    for (let i = 0; i < 2000; i++) insert.run('x'.repeat(200));

    const at = new Date('2026-12-17T03:04:05.678Z');
    // A small step makes the copy take many turns of the event loop.
    const { backup, pruned } = await backupDb(db, backups, { now: at, pagesPerStep: 5 });
    expect(backup).toMatchObject({
      path: join(backups, 'captain-20261217T030405Z.db'),
      kind: 'daily',
      at: '2026-12-17T03:04:05.000Z',
      schemaVersion: null,
    });
    expect(backup.bytes).toBeGreaterThan(400_000);
    expect(statSync(backup.path).mode & 0o777).toBe(0o600);
    expect(pruned).toEqual([]);
    expect(count(backup.path, 'probe')).toBe(2000);
    // No WAL side files and no temp copy left behind.
    expect(readdirSync(backups)).toEqual(['captain-20261217T030405Z.db']);
    db.close();
  });

  test('a backup that cannot be written leaves nothing under a final name', async () => {
    const home = tmp();
    const db = openDb(':memory:');
    const notADir = join(home, 'file');
    writeFileSync(notADir, '');
    await expect(backupDb(db, notADir)).rejects.toThrow();
    expect(readdirSync(home)).toEqual(['file']);
  });

  test('retention keeps the newest N daily backups and touches nothing else', async () => {
    const dir = tmp();
    const theirs = [
      'claude.json.2026-12-01T00-00-00Z',
      'captain.db',
      'captain-notastamp.db',
      'notes.txt',
    ];
    for (const f of theirs) writeFileSync(join(dir, f), 'keep me');
    writeFileSync(join(dir, 'captain-v3-premigrate-20261201T000000Z.db'), 'old schema');
    writeFileSync(join(dir, '.captain-20261201T000000Z.db.tmp'), 'crashed half-way');
    const db = openDb(':memory:');
    for (let day = 10; day <= 14; day++) {
      await backupDb(db, dir, { now: new Date(`2026-12-${String(day)}T00:00:00Z`), keep: 3 });
    }
    const left = readdirSync(dir).sort();
    expect(left).toEqual(
      [
        ...theirs,
        'captain-v3-premigrate-20261201T000000Z.db',
        'captain-20261212T000000Z.db',
        'captain-20261213T000000Z.db',
        'captain-20261214T000000Z.db',
      ].sort(),
    );
    expect(listBackups(dir).map((b) => [b.kind, b.at])).toEqual([
      ['daily', '2026-12-14T00:00:00.000Z'],
      ['daily', '2026-12-13T00:00:00.000Z'],
      ['daily', '2026-12-12T00:00:00.000Z'],
      ['premigrate', '2026-12-01T00:00:00.000Z'],
    ]);
    expect(pruneBackups(dir, 'premigrate', 0)).toEqual([
      join(dir, 'captain-v3-premigrate-20261201T000000Z.db'),
    ]);
  });

  test('names: only our own patterns parse', () => {
    expect(parseBackupName('captain-20261217T000000Z.db')?.kind).toBe('daily');
    expect(parseBackupName('captain-v9-premigrate-20261217T000000Z.db')).toEqual({
      kind: 'premigrate',
      at: '2026-12-17T00:00:00.000Z',
      schemaVersion: 9,
    });
    for (const n of ['claude.json.20261217T000000Z', 'captain.db', 'captain-2026.db'])
      expect(parseBackupName(n)).toBeNull();
    expect(listBackups(join(tmp(), 'missing'))).toEqual([]);
  });
});

describe('backup before migrating', () => {
  const upTo = (v: number) => MIGRATIONS.filter((m) => m.version <= v);

  test('an existing database is copied, named by the version it came from', () => {
    const home = tmp();
    const backups = join(home, 'backups');
    const path = join(home, 'captain.db');
    const latest = MIGRATIONS.at(-1)?.version ?? 0;
    const old = openDb(path, { migrations: upTo(latest - 1) });
    old.exec('CREATE TABLE probe (x TEXT)');
    old.prepare('INSERT INTO probe VALUES (?)').run('before');
    old.close();

    const seen: string[] = [];
    const db = openDb(path, {
      backupsDir: backups,
      now: new Date('2026-12-17T00:00:00Z'),
      onBackup: (b) => seen.push(b.path),
    });
    expect(schemaVersion(db)).toBe(latest);
    const copy = join(backups, `captain-v${String(latest - 1)}-premigrate-20261217T000000Z.db`);
    expect(seen).toEqual([copy]);
    expect(listBackups(backups)).toMatchObject([
      { kind: 'premigrate', schemaVersion: latest - 1, path: copy },
    ]);
    expect(count(copy, 'probe')).toBe(1);
    const c = new Database(copy, { readonly: true });
    expect(schemaVersion(c)).toBe(latest - 1);
    c.close();
    db.close();

    // Up to date now: opening again copies nothing.
    openDb(path, { backupsDir: backups }).close();
    expect(listBackups(backups)).toHaveLength(1);
  });

  test('a new database is not copied, and only the newest few copies are kept', () => {
    const home = tmp();
    const backups = join(home, 'backups');
    openDb(join(home, 'new.db'), { backupsDir: backups }).close();
    expect(existsSync(backups)).toBe(false);

    for (let i = 1; i <= 5; i++) {
      const path = join(home, `old${String(i)}.db`);
      openDb(path, { migrations: upTo(1) }).close();
      openDb(path, {
        backupsDir: backups,
        now: new Date(`2026-12-1${String(i)}T00:00:00Z`),
      }).close();
    }
    expect(listBackups(backups).map((b) => b.at)).toEqual([
      '2026-12-15T00:00:00.000Z',
      '2026-12-14T00:00:00.000Z',
      '2026-12-13T00:00:00.000Z',
    ]);
  });

  test('a newer schema is refused with a pointer to the backups', () => {
    const home = tmp();
    const path = join(home, 'captain.db');
    const db = openDb(path);
    db.pragma('user_version = 999');
    db.close();
    let err: unknown;
    try {
      openDb(path, { backupsDir: join(home, 'backups') });
    } catch (e) {
      err = e;
    }
    expect(err).toBeInstanceOf(CaptainError);
    expect((err as CaptainError).hint).toContain(join(home, 'backups'));
    expect(existsSync(join(home, 'backups'))).toBe(false);
  });
});
