// 12/22: the chat marks a message ✅ once its task is done, so the history says which message
// Captain created a task from.
import type { CaptainMessage, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'the message a task comes from',
  { timeout: 90_000 },
  () => {
    test('is in the history, once for a tree, and not for the task the person makes', async () => {
      const w = await world({ agents: { captain: 'captain-plan-order' } });
      const rows = async () =>
        (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
      await w.capJson`captain send ${'let people log in'}`;
      await expect
        .poll(async () => (await rows()).some((m) => m.body.endsWith(' created')), {
          timeout: 30_000,
        })
        .toBe(true);
      const { nodes } = await w.capJson<{ nodes: TaskNode[] }>`task tree`;
      const root = nodes.find((n) => n.parentId === null);
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'By hand'}`;
      // It hears of that one with its next message.
      await w.capJson`captain send ${'thanks'}`;
      await expect
        .poll(() => w.agentLog().some((e) => String(e['text']).includes('"By hand" was created')))
        .toBe(true);
      const asked = (await rows()).find((m) => m.kind === 'user_text' && m.origin === 'user');
      const made = (await rows()).filter((m) => m.kind === 'event' && m.body.endsWith(' created'));
      expect(made.map((m) => [m.turnId, m.body])).toEqual([
        [asked?.turnId, `task ${root?.id ?? '?'} created`],
      ]);
      expect(task.id).not.toBe(root?.id);
    });
  },
);
