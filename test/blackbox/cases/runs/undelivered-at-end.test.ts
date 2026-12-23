// Desktop dogfood #632: the person's message waited for the worker's prompt while the run was ended
// (its verifier had just passed). It was dropped and left an English "could not be delivered" card
// for a run that no longer existed. Now it goes to Captain, and no card is left.
import { renameSync } from 'node:fs';
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map((m) => m.body);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a message the run ended before taking',
  { timeout: 90_000 },
  () => {
    test('goes to Captain and leaves no card', async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'busy-long' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the worker busy', async () => {
        const { text } = await w.capJson<{ text: string }>`run screen ${run.id}`;
        return text.includes('Working on it');
      });
      const sent = w.capJson`run send ${run.id} --text ${'也把标题改短一点'}`;
      await new Promise((r) => setTimeout(r, 300));
      await w.cap`run stop ${run.id} --yes --force`;
      await sent;

      await until('Captain told', async () =>
        (await history(w)).some((b) => b.includes('也把标题改短一点')),
      );
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      expect(asks.filter((a) => a.body.includes('could not be delivered'))).toEqual([]);
    });

    test('a message still in Claude’s own queue when the run stops goes to Captain (#651)', async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'busy-queues-input' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the worker busy', async () => {
        const { run: r } = await w.capJson<{ run: Run }>`run get ${run.id}`;
        return r.state === 'working';
      });
      await w.capJson`run send ${run.id} --text ${'再加一行 source: curl'}`;
      await w.cap`run stop ${run.id} --yes --force`;

      await until('Captain told', async () =>
        (await history(w)).some((b) => b.includes('再加一行 source: curl')),
      );
    });

    // 12/23: only the run row said that it was not started, and nobody saw the words again.
    test('a message for a run that cannot be started again after a restart goes to Captain', async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'busy-queues-input' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the worker busy', async () => {
        const { run: r } = await w.capJson<{ run: Run }>`run get ${run.id}`;
        return r.state === 'working';
      });
      await w.capJson`run send ${run.id} --text ${'再加一行 source: curl'}`;
      await w.daemon.stop();
      renameSync(run.cwd, `${run.cwd}-moved`);
      await w.daemon.start();

      await until('Captain told', async () =>
        (await history(w)).some((b) => b.includes('再加一行 source: curl')),
      );
    });
  },
);
