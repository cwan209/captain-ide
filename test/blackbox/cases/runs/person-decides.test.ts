// Exploratory test V1 (12/22): a worker gets a few seconds before it is stopped. Handing over in that
// time turned the person's "cancelled", "blocked" or "done" back into "verify": the task was checked,
// marked done and merged. The same after `run stop` (D22). And a subtask whose turn to start came after
// its parent was cancelled started all the same (D23). Rust only: the TS daemon is frozen.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import {
  approve,
  approvedTree,
  live,
  node,
  release,
  setIntent,
  sleep,
  until,
  workers,
  working,
} from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a status the person sets while a worker is at work',
  { timeout: 90_000 },
  () => {
    async function atWork() {
      const w = await world({
        agents: { worker: 'gated-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Work'} --phase approved --brief ${'b'} --acceptance ${'a'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id} --role worker`;
      await until('the worker to work', () => working(w, task.id));
      return { w, id: task.id, run: run.id };
    }

    async function keeps(w: World, id: string, state: string): Promise<void> {
      await until('the worker to end', async () => !(await workers(w, id)).some(live));
      await sleep(1000);
      expect((await node(w, id)).intent).toBe(state);
      const all = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;
      expect(all.filter((r) => r.role === 'verifier')).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    }

    test.each(['cancelled', 'blocked', 'done'])(
      '%s stays, though the worker hands over a moment later',
      async (state) => {
        const { w, id } = await atWork();
        await setIntent(w, id, state);
        release(w, id);
        await keeps(w, id, state);
      },
    );

    test('a worker told to stop hands nothing over', async () => {
      const { w, id, run } = await atWork();
      const stopping = w.cap`run stop ${run} --yes`;
      await sleep(300);
      release(w, id);
      await stopping;
      await keeps(w, id, 'todo');
    });

    test('a subtask waiting for its turn does not start once its parent is cancelled', async () => {
      // The leader takes 3 s to come up; A's run waits for it, and B waits for A's.
      const w = await world({
        agents: { worker: 'gated-task', leader: 'slow-start' },
        env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_MAX_WORKERS: '2' },
      });
      const { root, kids } = await approvedTree(w, ['A', 'B']);
      await approve(w, root);
      const ids = Object.values(kids).map((k) => k.id);
      const started = async () =>
        (await Promise.all(ids.map((id) => workers(w, id)))).filter((r) => r.length > 0).length;
      await until('the first worker', async () => (await started()) === 1);
      await setIntent(w, root.id, 'cancelled');
      await sleep(6000);
      expect(await started()).toBe(1);
      await until('every run to end', async () => {
        const all = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;
        return !all.some(live);
      });
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
