// Exploratory C25 and C26 (12/23): a trial went on to its end after its task was cancelled, and a
// restart started the cancelled task's workers again. A checker that was just starting when the
// trial stopped stayed for good.
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const LIVE = ['queued', 'starting', 'working', 'idle', 'blocked'];

async function start(w: World): Promise<{ task: Task; id: string }> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'}`;
  const started = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'haiku'} --budget ${'2'} --verifier ${'opus'}`;
  return { task, id: started.trial?.id ?? '' };
}

const runs = async (w: World, task: Task) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;

/** The trial is stopped and stays so, with no agent left. */
async function over(w: World, task: Task, id: string): Promise<void> {
  const state = async () => (await w.capJson<{ state: string }>`trial show ${id}`).state;
  await until('the trial to stop', async () => (await state()) === 'stopped');
  await new Promise((r) => setTimeout(r, 4_000));
  expect((await runs(w, task)).filter((r) => LIVE.includes(r.state))).toEqual([]);
  expect(await state()).toBe('stopped');
}

describe.skipIf(!realDaemonAvailable())(
  'a trial that is not wanted any more',
  { timeout: 120_000 },
  () => {
    test.each([false, true])('its task is cancelled (daemon killed: %s)', async (killed) => {
      const w = await world({ agents: { worker: 'trial-work-cut', verifier: 'verify-pass' } });
      const { task, id } = await start(w);
      const half = join(w.home, 'worktrees', `${task.id}-try-1`, 'half.txt');
      await until('half the work', () => Promise.resolve(existsSync(half)));
      const { version } = await node(w, task.id);
      await w.capJson`task set ${task.id} --intent cancelled --expect-version ${version}`;
      if (killed) {
        await w.daemon.kill9();
        await w.daemon.start();
      }
      await over(w, task, id);
      expect(await runs(w, task)).toHaveLength(1);
    });

    // Finished is not cancelled: evals run on finished tasks. The daemon stopped their workers with
    // the task's own, and the version read as failed.
    test('its task is marked done: every version goes on', async () => {
      const w = await world({ agents: { worker: 'trial-work-cut', verifier: 'verify-pass' } });
      const { task, id } = await start(w);
      const half = join(w.home, 'worktrees', `${task.id}-try-1`, 'half.txt');
      await until('half the work', () => Promise.resolve(existsSync(half)));
      const { version } = await node(w, task.id);
      await w.capJson`task set ${task.id} --intent done --expect-version ${version}`;
      await new Promise((r) => setTimeout(r, 6_000));
      expect((await runs(w, task)).filter((r) => LIVE.includes(r.state))).toHaveLength(1);
      expect((await w.capJson<{ state: string }>`trial show ${id}`).state).toBe('running');
    });

    test('it is stopped while its checker starts', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'idle' } });
      const { task, id } = await start(w);
      await until('the checker', async () =>
        (await runs(w, task)).some((r) => r.role === 'verifier'),
      );
      await w.capJson`trial stop ${id}`;
      await over(w, task, id);
    });
  },
);
