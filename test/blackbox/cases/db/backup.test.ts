// §5.7 / §7.2: `capi db backup` writes an online copy of the database that opens on its own and
// restores by copying it over captain.db; the daily schedule takes one soon after start and again
// once a day has passed.
import { copyFileSync, existsSync, readdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { DbBackup, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const ours = (dir: string) => readdirSync(dir).filter((f) => /^captain-\d{8}T\d{6}Z\.db$/.test(f));

async function until(check: () => boolean, ms = 10_000): Promise<void> {
  const end = Date.now() + ms;
  while (!check()) {
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 100));
  }
}

describe.skipIf(!realDaemonAvailable())('db backup', () => {
  test('capi db backup: the file opens, passes integrity_check, and restores', async () => {
    const w = await world();
    const { task: before } = await w.capJson<{ task: Task }>`task new ${'Before the backup'}`;
    const { backup } = await w.capJson<{ backup: DbBackup; pruned: string[] }>`db backup`;
    expect(backup.kind).toBe('daily');
    expect(backup.path.startsWith(join(w.home, 'backups'))).toBe(true);
    expect(existsSync(backup.path)).toBe(true);
    // A standalone file: no WAL beside it, no temp copy left.
    expect(readdirSync(join(w.home, 'backups'))).toEqual([backup.path.split('/').at(-1)]);

    const copy = new DatabaseSync(backup.path, { readOnly: true });
    try {
      expect(copy.prepare('PRAGMA integrity_check').get()).toEqual({ integrity_check: 'ok' });
      expect(copy.prepare('SELECT title FROM tasks WHERE id = ?').get(before.id)).toEqual({
        title: 'Before the backup',
      });
    } finally {
      copy.close();
    }

    const listed = await w.capJson<{
      dir: string;
      items: DbBackup[];
      auto: { enabled: boolean };
    }>`db backups`;
    expect(listed.dir).toBe(join(w.home, 'backups'));
    expect(listed.items).toEqual([backup]);
    // Test mode keeps the schedule off unless asked.
    expect(listed.auto.enabled).toBe(false);
    // The human-readable form names the file too.
    expect((await w.cap`db backups`).stdout).toContain(backup.path);

    // Manual restore (§5.7): stop the daemon, copy the backup over the DB, start it again.
    const { task: after } = await w.capJson<{ task: Task }>`task new ${'After the backup'}`;
    await w.daemon.stop();
    const db = join(w.home, 'captain.db');
    if (IMPL === 'rust') {
      // A clean stop leaves nothing in the -wal: it would be applied to the restored copy, and a
      // copy of captain.db alone would miss it.
      expect(readdirSync(w.home).filter((f) => f.startsWith('captain.db-'))).toEqual([]);
      const stopped = new DatabaseSync(db, { readOnly: true });
      try {
        expect(stopped.prepare('SELECT title FROM tasks WHERE id = ?').get(after.id)).toEqual({
          title: 'After the backup',
        });
      } finally {
        stopped.close();
      }
    }
    for (const side of ['-wal', '-shm']) rmSync(db + side, { force: true });
    copyFileSync(backup.path, db);
    await w.daemon.start();
    await expect(w.capJson`task get ${before.id}`).resolves.toBeDefined();
    await expect(w.capJson`task get ${after.id}`).rejects.toMatchObject({ code: 'not_found' });
  });

  // Started empty instead, a week of daily backups would push out every good one.
  test.skipIf(IMPL !== 'rust' || CLI_IMPL !== 'rust')(
    'a lost database is refused, and capi says why and what to do',
    async () => {
      const w = await world();
      const { backup } = await w.capJson<{ backup: DbBackup }>`db backup`;
      await w.daemon.stop();
      const db = join(w.home, 'captain.db');
      rmSync(db);
      expect((await w.cap`daemon run`).code).not.toBe(0);
      expect(existsSync(db)).toBe(false);
      for (const r of [await w.cap`status`, await w.cap`daemon status`, await w.cap`doctor`]) {
        const said = r.stdout + r.stderr;
        expect(said).toContain('is missing or empty');
        expect(said).toContain(backup.path);
      }

      copyFileSync(backup.path, db);
      await w.daemon.start();
      expect((await w.cap`status`).code).toBe(0);
      expect(existsSync(join(w.home, 'captaind.start-error'))).toBe(false);
    },
  );

  test('daily schedule: one soon after start, the next once a day has passed, oldest pruned', async () => {
    const w = await world({ env: { CAPTAIN_DB_BACKUP: '1', CAPTAIN_DB_BACKUP_KEEP: '2' } });
    const dir = join(w.home, 'backups');
    await until(() => existsSync(dir) && ours(dir).length === 1);
    await w.clock.advance('2h');
    await new Promise((r) => setTimeout(r, 500));
    expect(ours(dir)).toHaveLength(1);
    const [first] = ours(dir);
    await w.clock.advance('25h');
    await until(() => ours(dir).length === 2);
    await w.clock.advance('25h');
    // Three taken, two kept: the first is the one pruned.
    await until(() => ours(dir).length === 2 && first !== undefined && !ours(dir).includes(first));
    const listed = await w.capJson<{ items: DbBackup[]; auto: { keep: number } }>`db backups`;
    expect(listed.auto.keep).toBe(2);
    expect(listed.items).toHaveLength(2);
  });
});
