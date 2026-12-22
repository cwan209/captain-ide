// A tree without a leader at work whose subtasks are done is checked all the same (exploratory V3,
// 12/22: it stayed in todo). Rust only.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import {
  approve,
  approvedTree,
  node,
  release,
  setIntent,
  sleep,
  until,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

const start = (verifier: string) =>
  world({
    agents: { worker: 'gated-commit', leader: 'idle', verifier },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
  });

const runs = async (w: World, role: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter((r) => r.role === role);

async function finished(w: World, id: string): Promise<void> {
  await until('done', async () => (await node(w, id)).intent === 'done', 60_000);
  expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  expect((await checkInvariants(w)).violations).toEqual([]);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a tree without a leader at work',
  { timeout: 120_000 },
  () => {
    test('a subtask moved under another task while it is checked: that task is checked next', async () => {
      const w = await start('verify-gated');
      const { root, kids } = await approvedTree(w, ['A', 'B']);
      const id = kids['A']?.id ?? '';
      await approve(w, root);
      await until('a worker', () => working(w, id));
      release(w, id);
      await until('a verifier', async () =>
        (await runs(w, 'verifier')).some((r) => r.state === 'working'),
      );
      const { task: other } = await w.capJson<{
        task: Task;
      }>`task new ${'Other'} --phase approved --brief b --acceptance a`;
      await w.capJson`task move ${id} ${other.id} --expect-version ${(await node(w, id)).version}`;
      release(w, `verify-${id}`);
      release(w, `verify-${other.id}`);
      await finished(w, other.id);
    });

    test('its leader was stopped by the person: still checked', async () => {
      const w = await start('verify-pass');
      const { root, kids } = await approvedTree(w, ['A']);
      const id = kids['A']?.id ?? '';
      await approve(w, root);
      await until('a worker', () => working(w, id));
      const [leader] = await runs(w, 'leader');
      await w.capJson`run stop ${leader?.id ?? ''} --yes`;
      release(w, id);
      await finished(w, root.id);
    });

    test('taken up again by the person with nothing new done: not checked by itself', async () => {
      const w = await start('verify-pass');
      const { root, kids } = await approvedTree(w, ['A']);
      const id = kids['A']?.id ?? '';
      await approve(w, root);
      release(w, id);
      await finished(w, root.id);
      const before = (await runs(w, 'verifier')).length;
      await setIntent(w, root.id, 'todo');
      await sleep(3000);
      expect((await node(w, root.id)).intent).toBe('todo');
      expect(await runs(w, 'verifier')).toHaveLength(before);
    });
  },
);
