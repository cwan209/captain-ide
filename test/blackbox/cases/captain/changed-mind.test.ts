// Real Claude, 12/25: "until 18:00, not 23:00" became a task that quoted nobody. Its verifier held it
// against the approved plan, and a card asked the person what they had said four minutes before.
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'a decision changed in the chat',
  { timeout: 90_000 },
  () => {
    // Put into a subtask that stood already it was still held against the plan (exploratory, 12/25).
    test.each([
      [
        'became',
        'captain-changed-mind',
        'Close earlier',
        'the task “Close earlier” comes from this',
      ],
      ['changed', 'captain-changed-brief', 'List', 'the task “List” was told of this'],
      ['may have changed', 'captain-two-messages', 'List', 'perhaps for the task “List”'],
    ])('stands in the brief of the task it %s, in the words of the person', async (...of) => {
      const [, captain, title, how] = of;
      const w = await world({ agents: { captain } });
      const { task: root } = await w.capJson<{ task: Task }>`task new Booking --phase draft`;
      await w.capJson`task new List --parent ${root.id} --phase draft --brief b --acceptance ok`;
      const parts = { goal: 'g', decisions: [{ choice: 'Until 23:00', why: 'w' }] };
      await w.capJson`plan write ${root.id} --expect-version 0 --parts ${JSON.stringify(parts)}`;
      const { task: now } = await w.capJson<{ task: Task }>`task get ${root.id}`;
      await w.capJson`plan approve ${root.id} --expect-version ${now.version}`;
      // Read together with a question, nobody knows which of the two the task is for (12/25).
      if (captain === 'captain-two-messages') await w.capJson`captain send ${'how far are you?'}`;
      await w.capJson`captain send ${'until 18:00, not 23:00'}`;

      const brief = async () => {
        const { nodes } = await w.capJson<{ nodes: TaskNode[] }>`task tree ${root.id}`;
        const made = nodes.find((n) => n.title === title);
        return made ? (await w.capJson<{ brief: string }>`task brief ${made.id}`).brief : '';
      };
      await expect.poll(brief, { timeout: 40_000 }).toContain(`“until 18:00, not 23:00” (${how})`);
      expect(await brief()).toContain('- Until 23:00');
    });

    // Said on the task's own page it reached only the leader (exploratory HS168, 12/25).
    test('said to the leader or in a comment on the plan it stands in every brief below', async () => {
      const w = await world({ agents: { leader: 'leader-waits', worker: 'idle' } });
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new Booking --no-repo --phase draft`;
      const { task: list } = await w.capJson<{
        task: Task;
      }>`task new List --parent ${root.id} --phase draft --brief b --acceptance ok`;
      const parts = { goal: 'g', decisions: [{ choice: 'Until 23:00', why: 'w' }] };
      await w.capJson`plan write ${root.id} --expect-version 0 --parts ${JSON.stringify(parts)}`;
      const { task: now } = await w.capJson<{ task: Task }>`task get ${root.id}`;
      await w.capJson`plan approve ${root.id} --expect-version ${now.version}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
      const state = async () => (await w.capJson<{ run: Run }>`run get ${run.id}`).run.state;
      await expect.poll(state, { timeout: 40_000 }).toBe('idle');
      await w.capJson`run send ${run.id} --text ${'until 18:00, not 23:00'}`;
      await w.capJson`comment add ${root.id} --field plan_prose --quote ${'Until 23:00'} --body ${'and no Sundays'}`;

      const brief = async () => (await w.capJson<{ brief: string }>`task brief ${list.id}`).brief;
      await expect
        .poll(brief, { timeout: 20_000 })
        .toContain('“until 18:00, not 23:00” (said to the agent that leads “Booking”)');
      expect(await brief()).toContain('“and no Sundays” (a comment on “Until 23:00” in the plan)');
    });
  },
);
