// Exploratory 12/23: a finished subtask moved out of a tree still at work showed done as a task of
// its own, with its commits on its branch only and nobody told.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const task = async (w: World, id: string) => (await w.capJson<{ task: Task }>`task get ${id}`).task;

const cards = async (w: World, id: string) =>
  (
    await w.capJson<{
      items: { id: string; taskId: string | null; body: string }[];
    }>`ask list --state open`
  ).items.filter((a) => a.taskId === id);

const heads = (w: World) =>
  (w.github?.calls() ?? [])
    .filter((x) => x[0] === 'pr' && x[1] === 'create')
    .map((x) => x[x.indexOf('--head') + 1] ?? '');

/** A finished subtask, moved to the top while its tree is still at work. */
async function movedOut() {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const { task: root } = await w.capJson<{
    task: Task;
  }>`task new Root --phase approved --brief go --acceptance ok`;
  const sub = async (title: string) =>
    (
      await w.capJson<{
        task: Task;
      }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
    ).task;
  const [a, b] = [await sub('A'), await sub('B')];
  await w.cap`run start ${a.id}`;
  await until('A to be done', async () => (await task(w, a.id)).intent === 'done');
  const { version } = await task(w, a.id);
  await w.capJson`task move ${a.id} null --expect-version ${version}`;
  await until('the card', async () => (await cards(w, a.id)).length === 1);
  return { w, root, a, b };
}

describe.skipIf(!realDaemonAvailable())(
  'a finished subtask moved to the top',
  { timeout: 180_000 },
  () => {
    test('is delivered when the person says so', async () => {
      const { w, a } = await movedOut();
      const [card] = await cards(w, a.id);
      expect(card?.body).toContain('Its commits are only on the branch');
      expect(heads(w)).toEqual([]);
      await w.capJson`ask answer ${card?.id ?? ''} --text ${'Open the PR'}`;
      await until('its PR', () => Promise.resolve(heads(w).length > 0));
      expect(heads(w)).toEqual([`captain/${a.id}`]);
    });

    test('goes with its old tree when that is finished first', async () => {
      const { w, root, a, b } = await movedOut();
      await w.cap`run start ${b.id}`;
      await until('B to be done', async () => (await task(w, b.id)).intent === 'done');
      if ((await task(w, root.id)).intent !== 'done') await w.cap`task verify ${root.id}`;
      await until('the PR of the tree', () => Promise.resolve(heads(w).length > 0));
      expect(heads(w)).toEqual([`captain/${root.id}`]);
      await until('the card to close', async () => (await cards(w, a.id)).length === 0);
    });
  },
);
