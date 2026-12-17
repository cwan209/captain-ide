import { existsSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { listBackups, openDb } from '@captain/core';
import { afterEach, describe, expect, test } from 'vitest';
import { createClock } from '../src/clock.ts';
import { DbBackups } from '../src/lifecycle/backup.ts';
import { createLogger } from '../src/log.ts';
import { quietLog, testConfig, tmpHome } from './helpers.ts';

const homes: string[] = [];
afterEach(() => {
  for (const h of homes.splice(0)) rmSync(h, { recursive: true, force: true });
});

const DAY = 86_400_000;

function setup(config: Partial<{ enabled: boolean; keep: number }> = {}) {
  const home = tmpHome();
  homes.push(home);
  const dir = join(home, 'backups');
  const db = openDb(join(home, 'captain.db'));
  const clock = createClock(() => Date.parse('2026-12-17T00:00:00Z'));
  const backups = new DbBackups({
    db,
    dir,
    clock,
    log: quietLog,
    config: { enabled: true, keep: 2, intervalMs: DAY, startDelayMs: 0, ...config },
  });
  return { home, dir, db, clock, backups };
}

const settle = () => new Promise((r) => setTimeout(r, 100));

describe('daily DB backup schedule', () => {
  test('config: on by default, off in test mode unless asked, knobs read from the environment', () => {
    const home = tmpHome();
    homes.push(home);
    expect(testConfig(home).dbBackup.enabled).toBe(false);
    const c = testConfig(home, {
      CAPTAIN_DB_BACKUP: '1',
      CAPTAIN_DB_BACKUP_KEEP: '3',
      CAPTAIN_DB_BACKUP_EVERY_MIN: '30',
    }).dbBackup;
    expect(c).toEqual({ enabled: true, keep: 3, intervalMs: 1_800_000, startDelayMs: 0 });
  });

  test('backs up soon after start when none exists, then again once a day has passed', async () => {
    const { dir, db, clock, backups } = setup();
    expect(backups.due()).toBe(true);
    backups.start();
    await settle();
    expect(listBackups(dir).map((b) => b.at)).toEqual(['2026-12-17T00:00:00.000Z']);
    expect(backups.due()).toBe(false);

    clock.advance(DAY / 2);
    await settle();
    expect(listBackups(dir)).toHaveLength(1);

    clock.advance(DAY);
    await settle();
    clock.advance(DAY);
    await settle();
    // Three taken, two kept.
    expect(listBackups(dir).map((b) => b.at)).toEqual([
      '2026-12-19T12:00:00.000Z',
      '2026-12-18T12:00:00.000Z',
    ]);
    expect(backups.overview()).toMatchObject({
      dir,
      auto: { enabled: true, keep: 2, intervalMinutes: 1440 },
    });
    await backups.stop();
    clock.advance(DAY * 2);
    await settle();
    expect(listBackups(dir)).toHaveLength(2);
    db.close();
  });

  test('disabled: no schedule, but a request still runs, and concurrent requests share one backup', async () => {
    const { dir, db, backups } = setup({ enabled: false });
    backups.start();
    await settle();
    expect(existsSync(dir)).toBe(false);
    // On request it still runs; two requests at once share one backup.
    const [a, b] = await Promise.all([backups.run(), backups.run()]);
    expect(a).toBe(b);
    expect(readdirSync(dir)).toHaveLength(1);
    expect(backups.latest()?.path).toBe(a.backup.path);
    await backups.stop();
    db.close();
  });

  test('a failed backup is logged and the schedule keeps going', async () => {
    const { home, db, backups } = setup();
    const lines: string[] = [];
    const broken = new DbBackups({
      db,
      dir: join(home, 'not-a-dir'),
      clock: createClock(),
      log: createLogger({ level: 'error', write: (l) => lines.push(l) }),
      config: { enabled: true, keep: 2, intervalMs: DAY, startDelayMs: 0 },
    });
    writeFileSync(join(home, 'not-a-dir'), '');
    broken.start();
    await settle();
    expect(lines).toHaveLength(1);
    expect(lines[0]).toContain('"msg":"db backup failed"');
    await broken.stop();
    await backups.stop();
    db.close();
  });
});
