// A model name Claude does not know (exploratory test 12/22, X5: gpt-9) failed the task with no card
// and no reason in its history. Now a Needs-you card says what Claude said and takes a model's name:
// it is set on the task the bad one came from, and the run starts again on it.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 20_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const open = async (w: World, taskId: string) =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId} --state open`).items;
const runs = async (w: World, taskId: string) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${taskId}`).items;
const model = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task.model;

async function card(w: World, taskId: string): Promise<Ask> {
  await until('the card', async () => (await open(w, taskId)).length > 0);
  const asks = await open(w, taskId);
  expect(asks).toHaveLength(1);
  const [ask] = asks;
  if (ask === undefined) throw new Error('no card');
  return ask;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a model Claude does not know',
  { timeout: 60_000 },
  () => {
    test('the card says why; a model named on it is set on the tree and the run starts again', async () => {
      const w = await world({ agents: { worker: 'knows-models' } });
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new ${'Shop'} --brief ${'b'} --model ${'gpt-9'}`;
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Say hi'} --brief ${'b'} --parent ${root.id}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      const ask = await card(w, task.id);
      expect(ask.kind).toBe('stuck');
      expect(ask.body).toContain('"gpt-9"');
      expect(ask.body).toContain('"Say hi"');
      expect(ask.body).toContain("There's an issue with the selected model (gpt-9)");
      expect(ask.options).toContain('sonnet');

      // A sentence is refused, and the card stays.
      const refused = await w.cap`ask answer ${ask.id} --text ${'use sonnet please'}`;
      expect(refused.code).toBe(7);
      expect((await open(w, task.id)).map((a) => a.id)).toEqual([ask.id]);

      await w.capJson`ask answer ${ask.id} --text ${'sonnet'}`;
      await until('the new run', async () =>
        (await runs(w, task.id)).some((r) => r.id !== run.id && r.state === 'idle'),
      );
      const all = await runs(w, task.id);
      expect(all).toHaveLength(2);
      expect(all.find((r) => r.id !== run.id)?.model).toBe('sonnet');
      // The name came from the root, so the root is mended and the subtask still inherits.
      expect(await model(w, root.id)).toBe('sonnet');
      expect(await model(w, task.id)).toBeNull();
      expect(await open(w, task.id)).toEqual([]);
    });

    test('a second bad name gets a card of its own; stopping the run closes it', async () => {
      const w = await world({ agents: { worker: 'knows-models' } });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Say hi'} --brief ${'b'} --model ${'gpt-9'}`;
      await w.capJson`run start ${task.id}`;
      const first = await card(w, task.id);
      await w.capJson`ask answer ${first.id} --text ${'gpt-10'}`;
      await until('the second card', async () =>
        (await open(w, task.id)).some((a) => a.body.includes('"gpt-10"')),
      );
      const second = await card(w, task.id);
      await w.capJson`run stop ${second.runId ?? ''} --yes`;
      await until('the card to close', async () => (await open(w, task.id)).length === 0);
    });

    // Exploratory test 12/22, Y10: the restart said the agent had been in the middle of a step.
    test('a daemon restart leaves the same one card, and its answer still works', async () => {
      const w = await world({ agents: { worker: 'knows-models' } });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Say hi'} --brief ${'b'} --model ${'gpt-9'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      const before = await card(w, task.id);
      await w.daemon.kill9();
      await w.daemon.start();
      await until('the resumed run to fail', async () =>
        (await open(w, task.id)).some((a) => a.id !== before.id && a.kind === 'stuck'),
      );
      const ask = await card(w, task.id);
      expect(ask.body).toContain('"gpt-9"');
      expect(ask.runId).not.toBe(run.id);
      await w.capJson`ask answer ${ask.id} --text ${'sonnet'}`;
      await until('the run on sonnet', async () =>
        (await runs(w, task.id)).some((r) => r.model === 'sonnet' && r.state === 'idle'),
      );
      expect(await open(w, task.id)).toEqual([]);
    });
  },
);
