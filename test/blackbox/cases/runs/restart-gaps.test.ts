// Exploratory D3 and D5 (12/22): a daemon stopped right after it recorded a worker's run never
// started that worker, and one stopped right after a worker handed over never verified the task.
// Both waited for good without a card. Rust only: the TS daemon is frozen.
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

/** Waits for a row in the daemon's own database: `capi` is too slow to catch these moments. */
async function seen(w: World, sql: string): Promise<void> {
  const db = new DatabaseSync(join(w.home, 'captain.db'), { readOnly: true });
  try {
    const query = db.prepare(sql);
    const end = Date.now() + 30_000;
    while (query.get() === undefined) {
      if (Date.now() > end) throw new Error(`timed out waiting for ${sql}`);
      await new Promise((r) => setTimeout(r, 1));
    }
  } finally {
    db.close();
  }
}

const MOMENTS = [
  [
    'its worker was recorded and not started',
    `SELECT 1 FROM events WHERE type = 'run.created' AND payload LIKE '%"role":"worker"%'`,
  ],
  [
    'its worker handed it over',
    `SELECT 1 FROM events WHERE type = 'task.updated' AND payload LIKE '%"intent":"verify"%'`,
  ],
] as const;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a task goes on after the daemon stopped at the wrong moment',
  { timeout: 120_000 },
  () => {
    test.each(MOMENTS)('%s', async (_, sql) => {
      const w = await world({
        agents: { worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'One'} --phase approved --brief ${'say hi'} --acceptance ${'file exists'}`;
      const starting = w.cap`run start ${task.id} --json`;
      await seen(w, sql);
      await w.daemon.kill9();
      await starting.catch(() => undefined);
      await w.daemon.start();
      const end = Date.now() + 40_000;
      let intent = '';
      while (intent !== 'done') {
        if (Date.now() > end) throw new Error(`the task stayed ${intent}`);
        await new Promise((r) => setTimeout(r, 250));
        intent = (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
      }
      const runs = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;
      expect(runs.filter((r) => r.role === 'verifier' && r.state === 'exited')).not.toEqual([]);
      const open = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      expect(open.filter((a) => a.kind === 'stuck')).toEqual([]);
    });

    // Runs start one after another, so with several the later ones are queued for seconds.
    test.each(['kill9', 'stop'] as const)('several workers were queued, %s', async (how) => {
      const w = await world({
        agents: { worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      const tasks = await Promise.all(
        ['One', 'Two', 'Three', 'Four'].map(
          async (t) =>
            (
              await w.capJson<{
                task: Task;
              }>`task new ${t} --phase approved --brief ${'say hi'} --acceptance ${'file exists'}`
            ).task.id,
        ),
      );
      const starting = Promise.allSettled(tasks.map((id) => w.cap`run start ${id} --json`));
      // All four asked for: one the daemon never heard of is nobody's to start after the restart.
      await seen(
        w,
        `SELECT 1 FROM runs GROUP BY role HAVING count(*) = 4 AND sum(state = 'queued') >= 3`,
      );
      await w.daemon[how]();
      await starting;
      await w.daemon.start();
      const left = async (): Promise<string[]> => {
        const all = await Promise.all(
          tasks.map(async (id) => (await w.capJson<{ task: Task }>`task get ${id}`).task),
        );
        return all.filter((t) => t.intent !== 'done').map((t) => `${t.title}: ${t.intent}`);
      };
      const end = Date.now() + 40_000;
      let open = await left();
      while (open.length > 0) {
        if (Date.now() > end) {
          const runs = await w.cap`run list --limit 200 --json`;
          throw new Error(`not done: ${open.join(', ')}\n${runs.stdout}`);
        }
        await new Promise((r) => setTimeout(r, 250));
        open = await left();
      }
    });
  },
);
