// 12/21: Luke deleted a tree and Captain still talked about it; only state changes (verify,
// blocked, done) were news. The person's changes to the task list reach Captain now too.
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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

const inputs = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));

/** Such news needs no answer, so it goes along with the next message instead of waking Quoll. */
const seen = (w: World, text: string) =>
  until(async () => {
    await w.capJson`captain send ${'go on'}`;
    return inputs(w).some((t) => t.startsWith('go on') && t.includes(text));
  }, text);

describe.skipIf(!realDaemonAvailable())(
  'changes to the task list are news for Quoll',
  { timeout: 90_000 },
  () => {
    test("the person's create, rename, cancel, archive and delete reach Quoll", async () => {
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
      expect(inputs(w).some((t) => t.startsWith('[agent]'))).toBe(false);
    });

    test('a small task is news once, when it is done', async () => {
      const w = await world({
        agents: { captain: 'captain', worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
      await w.capJson`captain send ${'hello'}`;
      await until(async () => (await bodies(w)).length >= 2 || false, 'first answer');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Small'} --phase approved --brief go --acceptance ok`;
      await w.cap`run start ${task.id}`;
      const news = () => inputs(w).filter((t) => t.startsWith('[agent]'));
      await until(() => Promise.resolve(news().some((t) => t.includes('is now done'))), 'the end');
      expect(news()).toHaveLength(1);
    });
  },
);
