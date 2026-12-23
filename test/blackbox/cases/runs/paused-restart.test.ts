// Exploratory C18 (12/23): the person paused or cancelled a tree, and the daemon stopped before it
// had stopped the tree's agents. The next daemon carried them all on, and they went to work again.
// Rust only.
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const LIVE = ['queued', 'starting', 'working', 'idle', 'blocked'];

async function live(w: World): Promise<string[]> {
  const { items } = await w.capJson<{ items: Run[] }>`run list --limit 200`;
  return items.filter((r) => LIVE.includes(r.state)).map((r) => `${r.role} ${r.state}`);
}

/** Waits for the person's change in the daemon's own database: `capi` answers too late. */
async function stored(w: World, intent: string): Promise<void> {
  const db = new DatabaseSync(join(w.home, 'captain.db'), { readOnly: true });
  try {
    const query = db.prepare('SELECT 1 FROM tasks WHERE intent = ?');
    const end = Date.now() + 30_000;
    while (query.get(intent) === undefined) {
      if (Date.now() > end) throw new Error(`no task became ${intent}`);
      await new Promise((r) => setTimeout(r, 1));
    }
  } finally {
    db.close();
  }
}

describe.skipIf(!realDaemonAvailable())(
  'a tree the person stopped stays stopped after a restart',
  { timeout: 120_000 },
  () => {
    test.each([
      ['cancelled', 'kill9'],
      ['blocked', 'kill9'],
      ['blocked', 'stop'],
    ] as const)('%s, %s', async (intent, how) => {
      const w = await world({
        agents: { leader: 'idle', worker: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: tree } = await w.capJson<{
        task: Task;
      }>`task new ${'Tree'} --phase draft --brief ${'say hi'} --acceptance ${'file exists'}`;
      const root = tree.id;
      for (const title of ['One', 'Two']) {
        await w.capJson`task new ${title} --parent ${root} --phase draft --brief ${'say hi'} --acceptance ${'file exists'}`;
      }
      const version = async (): Promise<string> =>
        String((await w.capJson<{ task: Task }>`task get ${root}`).task.version);
      await w.capJson`plan approve ${root} --expect-version ${await version()}`;
      const workers = async (): Promise<number> =>
        (await live(w)).filter((r) => /^worker (working|idle)/.test(r)).length;
      await expect.poll(workers, { timeout: 40_000 }).toBe(2);

      const set = w.cap`task set ${root} --intent ${intent} --expect-version ${await version()}`;
      await stored(w, intent);
      await w.daemon[how]();
      await set.catch(() => undefined);
      await w.daemon.start();
      // Runs are carried on one after another within a few seconds.
      await new Promise((r) => setTimeout(r, 5000));
      expect(await live(w)).toEqual([]);
      if (intent === 'cancelled') return;

      await w.capJson`task set ${root} --intent todo --expect-version ${await version()}`;
      await expect.poll(workers, { timeout: 40_000 }).toBe(2);
    });
  },
);
