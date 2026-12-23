// Luke 12/23: a follow-up goes into the tree it belongs to, a finished one too. Captain adds it as
// an approved subtask; the tree must open again, run it, and be checked and done again.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';
import {
  approve,
  approvedTree,
  child,
  node,
  release,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

const start = () =>
  world({
    agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
  });

const done = (w: World, id: string) =>
  until(`${id} done`, async () => (await node(w, id)).intent === 'done', 60_000);

const checks = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.role === 'verifier' && r.taskId === id,
  ).length;

/** Adds a subtask under the finished `root` and follows it until the tree is done again. */
async function grow(w: World, root: string): Promise<void> {
  const [ran, checked] = [(await workers(w, root)).length, await checks(w, root)];
  const more = await child(w, root, 'more', ['--phase', 'approved']);
  await until('the new subtask to work', () => working(w, more.id));
  expect((await node(w, root)).intent).not.toBe('done');
  release(w, more.id);
  await done(w, more.id);
  await done(w, root);
  // Checked again as a whole; its own old work is not done over.
  expect(await checks(w, root)).toBe(checked + 1);
  expect(await workers(w, root)).toHaveLength(ran);
  expect((await checkInvariants(w)).violations).toEqual([]);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a finished tree takes one more subtask',
  { timeout: 180_000 },
  () => {
    test('a tree with subtasks', async () => {
      const w = await start();
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      release(w, kids['a']?.id ?? '');
      await done(w, root.id);
      await grow(w, root.id);
    });

    test('a task one worker did alone', async () => {
      const w = await start();
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Alone'} --phase approved --brief b --acceptance a`;
      await w.capJson`run start ${task.id}`;
      release(w, task.id);
      await done(w, task.id);
      await grow(w, task.id);
    });
  },
);
