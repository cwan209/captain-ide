// Desktop dogfood #638: after 停止运行 the worker's own questions stayed open and answerable, though
// an answer is only ever sent to that run. They close with the run.
import type { Ask, Run, Task } from '@captain/protocol';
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

const open = async (w: World, taskId: string) =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId} --state open`).items;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a stopped run’s questions',
  { timeout: 60_000 },
  () => {
    test('close when the person stops the run', async () => {
      const w = await world({ agents: { worker: 'ask-then-finish' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Pick a cache'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the question', async () => (await open(w, task.id)).length > 0);
      expect((await open(w, task.id))[0]?.author).toBe(`run:${run.id}`);

      await w.capJson`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
      await until('the question closed', async () => (await open(w, task.id)).length === 0);
    });
  },
);
