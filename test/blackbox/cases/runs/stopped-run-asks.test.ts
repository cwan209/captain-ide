// Desktop dogfood #638: after 停止运行 the worker's own questions stayed open and answerable, though
// an answer is only ever sent to that run. They close with the run.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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

describe.skipIf(!realDaemonAvailable())('a stopped run’s questions', { timeout: 60_000 }, () => {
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

  // Exploratory HS84 (12/23): asked before a daemon restart, it has the old run's id, and stayed.
  test('close too when they were asked before a restart', async () => {
    const w = await world({ agents: { worker: 'asks-and-stops' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Name it'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the question', async () => (await open(w, task.id)).length === 1);
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await w.daemon.stop();
    await w.daemon.start();
    let next = '';
    await until('the worker resumed', async () => {
      const { items } = await w.capJson<{ items: Run[] }>`run list --limit 100`;
      next = items.find((r) => r.resumedFrom === run.id)?.id ?? '';
      return next !== '';
    });
    await w.capJson`wait --any ${next}:idle --timeout 30s`;
    expect(await open(w, task.id)).toHaveLength(1);

    await w.capJson`run stop ${next} --yes`;
    await until('the question closed', async () => (await open(w, task.id)).length === 0);
  });
});
