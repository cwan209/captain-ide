// Exploratory test V1 (12/22): a worker gets a few seconds before it is stopped. Handing over in that
// time turned the person's "cancelled", "blocked" or "done" back into "verify": the task was checked,
// marked done and merged. Rust only: the TS daemon is frozen.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { live, node, release, setIntent, sleep, until, workers, working } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a status the person sets while a worker is at work',
  { timeout: 90_000 },
  () => {
    test.each(['cancelled', 'blocked', 'done'])(
      '%s stays, though the worker hands over a moment later',
      async (state) => {
        const w = await world({
          agents: { worker: 'gated-task', verifier: 'verify-pass' },
          env: { CAPTAIN_AUTO_VERIFY: '1' },
        });
        const { task } = await w.capJson<{
          task: Task;
        }>`task new ${'Work'} --phase approved --brief ${'b'} --acceptance ${'a'}`;
        await w.capJson<{ run: Run }>`run start ${task.id} --role worker`;
        await until('the worker to work', () => working(w, task.id));

        await setIntent(w, task.id, state);
        release(w, task.id);
        await until('the worker to end', async () => !(await workers(w, task.id)).some(live));
        await sleep(1000);

        expect((await node(w, task.id)).intent).toBe(state);
        const all = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;
        expect(all.filter((r) => r.role === 'verifier')).toEqual([]);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );
  },
);
