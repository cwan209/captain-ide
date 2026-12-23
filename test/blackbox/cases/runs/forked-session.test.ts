// #408: Claude forks itself for a side question, and the fork's hooks carry the run's id. Its session
// replaced the run's, so the next daemon resumed a conversation that did not exist and started over.
import type { Run, Task } from '@captain/protocol';
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 40_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const get = async (w: World, id: string) => (await runs(w)).find((r) => r.id === id);

async function started(w: World, file: string): Promise<Run> {
  const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until(file, () => Promise.resolve(existsSync(join(run.cwd, file))));
  return run;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'the session of a run',
  { timeout: 120_000 },
  () => {
    test('a Claude the agent started by itself does not change it', async () => {
      const w = await world({ agents: { worker: 'forks-itself' } });
      const run = await started(w, 'forked');
      // The fork ended its turn, the agent has not.
      expect(await get(w, run.id)).toMatchObject({ sessionRef: run.sessionRef, state: 'working' });

      await w.daemon.kill9();
      await w.daemon.start();
      await until('the run that carries on', async () =>
        (await runs(w)).some((r) => r.resumedFrom === run.id && r.sessionRef === run.sessionRef),
      );
    });

    test('the person’s own /clear does', async () => {
      const w = await world({ agents: { worker: 'clears-itself' } });
      const run = await started(w, 'cleared');
      await until(
        'the new session',
        async () => (await get(w, run.id))?.sessionRef === '00000000-0000-4000-8000-000000000c1e',
      );
    });
  },
);
