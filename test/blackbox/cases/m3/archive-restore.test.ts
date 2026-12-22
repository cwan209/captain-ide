// Exploratory D13 and D16 (12/22): a tree archived with --stop-runs and restored lost its leader for
// good, and a task archived during its check was never checked again. Rust only.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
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
  'archived while agents run, then restored',
  { timeout: 120_000 },
  () => {
    test('a tree gets its leader and workers back and finishes', async () => {
      const w = await start('verify-pass');
      const { root, kids } = await approvedTree(w, ['A', 'B']);
      const ids = Object.values(kids).map((t) => t.id);
      await approve(w, root);
      for (const id of ids) await until('a worker', () => working(w, id));
      await w.capJson`task archive ${root.id} --stop-runs --yes`;
      expect((await runs(w, 'leader')).some(live)).toBe(false);
      await w.capJson`task unarchive ${root.id}`;
      await until('a new leader', async () => (await runs(w, 'leader')).some(live));
      for (const id of ids) {
        await until('its worker again', () => working(w, id));
        release(w, id);
      }
      await finished(w, root.id);
    });

    test('a tree whose last subtask finished as its leader was stopped is checked', async () => {
      const w = await start('verify-pass');
      const { root, kids } = await approvedTree(w, ['A']);
      await approve(w, root);
      const id = kids['A']?.id ?? '';
      await until('a worker', () => working(w, id));
      const [leader] = await runs(w, 'leader');
      await w.capJson`run stop ${leader?.id ?? ''} --yes`;
      await setIntent(w, id, 'done');
      await w.capJson`task archive ${root.id} --stop-runs --yes`;
      await w.capJson`task unarchive ${root.id}`;
      await finished(w, root.id);
    });

    test('a task being checked is checked again', async () => {
      const w = await start('verify-gated');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Write a file'} --phase approved --brief b --acceptance a`;
      await w.capJson`run start ${task.id}`;
      release(w, task.id);
      await until('a verifier', async () =>
        (await runs(w, 'verifier')).some((r) => r.state === 'working'),
      );
      await w.capJson`task archive ${task.id} --stop-runs --yes`;
      await w.capJson`task unarchive ${task.id}`;
      release(w, `verify-${task.id}`);
      await finished(w, task.id);
    });

    // Exploratory V5: the task is marked archived only once its agents have stopped. A pass in that
    // time made it done and landed it, and a second verifier started beside.
    test('a pass that comes while the archive stops the verifier lands nothing', async () => {
      const w = await start('verify-gated');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Write a file'} --phase approved --brief b --acceptance a`;
      await w.capJson`run start ${task.id}`;
      release(w, task.id);
      await until('a verifier', async () =>
        (await runs(w, 'verifier')).some((r) => r.state === 'working'),
      );
      const archiving = w.cap`task archive ${task.id} --stop-runs --yes --json`;
      await sleep(300);
      release(w, `verify-${task.id}`);
      expect((await archiving).code).toBe(0);
      await sleep(1500);

      const after = await node(w, task.id);
      expect(after.archivedAt).not.toBeNull();
      expect(after.intent).toBe('verify');
      expect(await runs(w, 'verifier')).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);

      await w.capJson`task unarchive ${task.id}`;
      await finished(w, task.id);
    });

    // Exploratory V4: twice the subtask passed and the tree was never checked, once the subtask
    // itself stayed in verify.
    test('a tree archived while its subtask is checked finishes', async () => {
      const w = await start('verify-gated');
      const { root, kids } = await approvedTree(w, ['A']);
      const id = kids['A']?.id ?? '';
      await approve(w, root);
      await until('a worker', () => working(w, id));
      release(w, id);
      await until('a verifier', async () =>
        (await runs(w, 'verifier')).some((r) => r.state === 'working'),
      );
      await w.capJson`task archive ${root.id} --stop-runs --yes`;
      await w.capJson`task unarchive ${root.id}`;
      release(w, `verify-${id}`);
      release(w, `verify-${root.id}`);
      await finished(w, root.id);
    });

    // An agent that started while the others were stopped refused the archive, with the leader
    // already gone.
    test('archived while agents are starting: archived, not refused halfway', async () => {
      const w = await start('verify-pass');
      const trees = [];
      for (let i = 0; i < 4; i++) trees.push(await approvedTree(w, ['A', 'B']));
      await Promise.all(
        trees.map(async ({ root }, i) => {
          await approve(w, root);
          await sleep(300 + i * 150);
          await w.capJson`task archive ${root.id} --stop-runs --yes`;
        }),
      );
      await sleep(1000);
      expect((await runs(w, 'leader')).filter(live)).toEqual([]);
      expect((await runs(w, 'worker')).filter(live)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
