// Exploratory TQ75 (12/24): one PR per subtask, and two of them change the same lines. The leader
// was asked which goes first, but the tree was checked without one of them in the same second and
// done, which stopped that leader.
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'two PRs of one plan conflict',
  { timeout: 120_000 },
  () => {
    test('the tree is not done before it is decided which goes first', async () => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { worker: 'commit-shared', verifier: 'verify-pass', leader: 'idle' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new Tree --phase draft --brief ${'all of it'} --acceptance ${'it exists'} --pr-per-subtask`;
      const parts: string[] = [];
      for (const title of ['First', 'Second']) {
        const { task } = await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase draft --brief ${'write shared.txt'} --acceptance ${'it exists'}`;
        parts.push(task.id);
      }
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      const cards = async () =>
        (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
          a.body.includes('conflicts with another finished subtask'),
        );
      await until('the question', async () => (await cards()).length > 0, 60_000);
      await sleep(3000);
      for (const id of parts) expect((await node(w, id)).intent).toBe('done');
      expect((await node(w, root.id)).intent).toBe('todo');
      const [card] = await cards();
      expect(card?.routeTo).toMatch(/^leader:/);

      // Nothing to do about it, says the person: then the tree goes on.
      await w.capJson`ask dismiss ${card?.id ?? ''}`;
      await until('the tree to be done', async () => (await node(w, root.id)).intent === 'done');
    });
  },
);
