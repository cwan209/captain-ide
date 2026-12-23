// Exploratory C27 (12/23): a tree the person marked done while its subtasks were still at work.
// They ended, were checked and were merged into the tree's own branch, and that was all: no PR, no
// card.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'a tree marked done while a subtask is at work',
  { timeout: 120_000 },
  () => {
    test('what the subtask makes after that is offered on a card, and goes out on a yes', async () => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { worker: 'commit-task', leader: 'idle', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
      });
      const { task: top } = await w.capJson<{
        task: Task;
      }>`task new Greeting --phase approved --brief hi --acceptance ok`;
      const { task: part } = await w.capJson<{
        task: Task;
      }>`task new Part --parent ${top.id} --phase approved --brief hi --acceptance ok`;
      const { version } = await node(w, top.id);
      // It asks first: a subtask is not finished.
      const asked = await w.cap`task set ${top.id} --intent done --expect-version ${version}`;
      expect(asked.code).toBe(9);
      expect(asked.stderr).toContain('1 subtask(s) of this task are not finished');
      await w.capJson`task set ${top.id} --intent done --expect-version ${version} --yes`;
      await w.capJson`run start ${part.id}`;

      const cards = async () =>
        (
          await w.capJson<{
            items: { id: string; taskId: string | null; body: string }[];
          }>`ask list --state open`
        ).items.filter((a) => a.taskId === top.id);
      await until('the card', async () => (await cards()).length === 1);
      const card = (await cards())[0];
      expect(card?.body).toContain('was marked done without passing verification');
      expect((await node(w, top.id)).intent).toBe('done');

      await w.capJson`ask answer ${card?.id ?? ''} --text ${'Open the PR'}`;
      await until('the PR', () =>
        Promise.resolve((w.github?.calls() ?? []).some((a) => a[0] === 'pr' && a[1] === 'create')),
      );
    });
  },
);
