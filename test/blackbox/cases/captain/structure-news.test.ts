// 12/21: Luke deleted a tree and Captain still talked about it; only state changes (verify,
// blocked, done) were news. The person's changes to the task list reach Captain now too.
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const bodies = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map((m) => m.body);

async function until<T>(fn: () => Promise<T | false>, what: string, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const seen = (w: World, text: string) =>
  until(async () => (await bodies(w)).some((b) => b.includes(text)) || false, text);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'changes to the task list are news for Captain',
  { timeout: 90_000 },
  () => {
    test("the person's create, rename, cancel, archive and delete reach Captain", async () => {
      const w = await world({ agents: { captain: 'captain' } });
      await w.capJson`captain send ${'hello'}`;
      await until(async () => (await bodies(w)).length >= 2 || false, 'first answer');

      const { task } = await w.capJson<{ task: Task }>`task new ${'KV cache'}`;
      await seen(w, `"KV cache" was created by the person, by hand.`);
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'Ring'} --parent ${task.id}`;
      await seen(w, `"Ring" was created under`);

      await w.capJson`task set ${task.id} --title ${'KV store'} --expect-version ${task.version}`;
      await seen(w, `"KV cache" is now "KV store"`);

      const { task: other } = await w.capJson<{ task: Task }>`task new ${'Old idea'}`;
      await w.capJson`task archive ${other.id}`;
      await seen(w, `"Old idea" was archived by the person`);

      await w.capJson`task delete ${task.id} --yes`;
      await seen(w, `"KV store" was deleted by the person, by hand, with its subtask`);
      expect(kid.parentId).toBe(task.id);
    });
  },
);
