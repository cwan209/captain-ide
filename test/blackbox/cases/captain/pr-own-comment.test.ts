// Real Claude, 12/25: the person read the PRs of a finished task and wrote on them on GitHub what
// else to change. For 7 and 11 minutes nobody heard it, until they said it again in the chat.
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'what the person writes on a PR',
  { timeout: 60_000 },
  () => {
    test('reaches Quoll once the task is done, and what others write there does not', async () => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { captain: 'captain-pr-list-hash' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new Queue`;
      await w.capJson`artifact add ${'https://github.com/acme/app/pull/7'} --task-id ${task.id} --kind pr`;
      await w.capJson`task set ${task.id} --intent done --expect-version ${task.version}`;
      await w.capJson`source add gh-mine --kind github-pr`;
      const poll = async (...said: { id: number; author: string; body: string }[]) => {
        w.github?.set([{ repo: 'acme/app', number: 7, headRef: branchOf(task), comments: said }]);
        await w.capJson`source poll gh-mine`;
      };
      await poll();
      await w.capJson`captain send ${'hello'}`;
      const told = async () =>
        (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.filter(
          (m) =>
            m.kind === 'user_text' && m.body.includes('The person wrote on their PR acme/app#7'),
        );
      const theirs = { id: 1, author: 'luke', body: 'Please rename it to HOLD_DAYS' };
      await poll(theirs);
      await expect.poll(async () => (await told()).length, { timeout: 30_000 }).toBe(1);
      expect((await told())[0]?.body).toContain('\n> Please rename it to HOLD_DAYS');
      await poll(theirs, { id: 2, author: 'ana', body: 'Why?' });
      await new Promise((r) => setTimeout(r, 3_000));
      expect(await told()).toHaveLength(1);
    });
  },
);
