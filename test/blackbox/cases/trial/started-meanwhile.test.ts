// Every version of an eval gets its dependencies installed first, minutes sometimes. The app goes on
// meanwhile, so the person can start the task itself: the eval must not run next to it.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('a task started while its eval gets ready', () => {
  test('the task goes on and the eval leaves nothing behind', async () => {
    const w = await world({ agents: { worker: 'asks-and-stops' } });
    const slow = 'case "$PWD" in *try*) sleep 2;; esac';
    writeFileSync(
      join(w.home, 'config.json'),
      JSON.stringify({ setup: { repos: { [w.repo]: [slow] } } }),
    );
    const { task } = await w.capJson<{
      task: Task;
    }>`task new Pages --phase approved --brief b --acceptance a`;
    const trial = w.cap`trial start ${task.id} --variants sonnet,haiku --budget 2 --json`;
    await new Promise((r) => setTimeout(r, 500));
    await w.capJson`run start ${task.id}`;
    const said = await trial;
    expect(said.stdout).toContain('has a live run');
    expect((await w.capJson<{ items: unknown[] }>`trial list`).items).toEqual([]);
    const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;
    expect(runs.map((r) => r.trialId ?? null)).toEqual([null]);
  }, 30_000);
});
