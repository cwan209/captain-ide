import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, expect, test } from 'vitest';
import { lockForRun, MAX_SLOTS, waitingFor } from './runs.ts';

let root: string;
let slots: string;
const live = (id: string) =>
  JSON.stringify({ pid: process.pid, id, kind: 'test', startedAt: new Date().toISOString() });

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'captain-runs-'));
  slots = join(root, 'slots');
  mkdirSync(slots);
});
afterEach(() => {
  rmSync(root, { recursive: true, force: true });
});

test('a run takes the desktop lock while every slot is busy', async () => {
  for (let n = 1; n <= MAX_SLOTS; n++)
    writeFileSync(join(slots, `slot-${String(n)}.lock`), live(`busy0${String(n)}`));
  const free = await lockForRun({ id: 'aaaaaa', kind: 'mac-check', root }, 'desktop', {
    waitMs: 0,
  });
  expect(existsSync(join(slots, 'desktop.lock'))).toBe(true);
  free();
  expect(existsSync(join(slots, 'desktop.lock'))).toBe(false);
});

test('giving up on a held lock leaves the lock and gives up the place in line', async () => {
  writeFileSync(join(slots, 'desktop.lock'), live('holder'));
  await expect(
    lockForRun({ id: 'aaaaaa', kind: 'mac-check', root }, 'desktop', { waitMs: -1 }),
  ).rejects.toThrow('gave up waiting for the desktop lock');
  expect(existsSync(join(slots, 'desktop.lock'))).toBe(true);
  expect(readdirSync(join(slots, 'desktop.queue'))).toEqual([]);
});

test('counts only the living in line', () => {
  expect(waitingFor('mac-check', root)).toBe(0);
  const queue = join(slots, 'mac-check.queue');
  mkdirSync(queue);
  writeFileSync(join(queue, '1-alive.json'), live('waiter'));
  // Above any pid a system hands out.
  writeFileSync(join(queue, '2-dead.json'), live('killed').replace(/"pid":\d+/, '"pid":99999999'));
  expect(waitingFor('mac-check', root)).toBe(1);
});
