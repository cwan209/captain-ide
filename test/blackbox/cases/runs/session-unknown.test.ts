// Exploratory test 12/26: Codex and Gemini name their sessions themselves. When Quoll was killed
// before the agent had said the name, it opened a session that never was, four times in over a
// minute, and then asked the person about it.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

test.skipIf(!realDaemonAvailable())(
  'an agent whose session has no name yet starts over at once after a crash',
  { timeout: 60_000 },
  async () => {
    const w = await world({ agents: { worker: 'idle' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Export'} --model gemini`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    // The fake agent never says Gemini's name for its session.
    await w.capJson`wait --any ${run.id}:starting --timeout 30s`;
    await w.daemon.kill9();
    await w.daemon.start();

    const runs = async () => (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
    const others = async () => (await runs()).filter((r) => r.id !== run.id);
    await expect.poll(async () => (await others())[0]?.state, { timeout: 20_000 }).toBe('starting');
    const next = await others();
    expect(next).toHaveLength(1);
    expect(next[0]).toMatchObject({ taskId: task.id, resumedFrom: null, cwd: run.cwd });
    expect(next[0]?.sessionRef).not.toBe(run.sessionRef);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  },
);
