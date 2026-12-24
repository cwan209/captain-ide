// Round 8 with real Claude, 12/24: as its tree was done, a leader found that a merge had broken the
// tests and asked the person. The daemon closed the card, and nobody ever heard of it.
import type { Ask, CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

async function asked() {
  const w = await world({
    agents: { captain: 'captain', worker: 'ask-then-finish', verifier: 'verify-pass' },
  });
  await w.capJson`captain send ${'hello'}`;
  const { task } = await w.capJson<{ task: Task }>`task new Cache --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  const asks = async () =>
    (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.filter(
      (a) => a.kind === 'question',
    );
  await until('the question', async () => (await asks()).length === 1);
  const news = async () =>
    (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
      .filter((m) => m.origin === 'agent' && m.kind === 'user_text')
      .map((m) => m.body)
      .filter((b) => b.includes('Postgres or SQLite'));
  return { w, task, asks, news };
}

describe.skipIf(!realDaemonAvailable())(
  'a question that is open when its task is done',
  { timeout: 90_000 },
  () => {
    test('reaches Captain when its card is closed', async () => {
      const { w, task, asks, news } = await asked();
      await w.capJson`task verify ${task.id}`;
      await until('the card to be closed', async () =>
        (await asks()).every((a) => a.state === 'dismissed'),
      );
      await until('Captain to hear it', async () => (await news()).length > 0);
      expect(await news()).toHaveLength(1);
      expect((await news())[0]).toContain('capi captain say');
    });

    test('is over when the person finished the task by hand', async () => {
      const { w, task, asks, news } = await asked();
      const { task: now } = await w.capJson<{ task: Task }>`task get ${task.id}`;
      await w.capJson`task set ${task.id} --intent done --expect-version ${String(now.version)}`;
      await until('the card to be closed', async () =>
        (await asks()).every((a) => a.state === 'dismissed'),
      );
      await new Promise((r) => setTimeout(r, 2000));
      expect(await news()).toEqual([]);
    });
  },
);
