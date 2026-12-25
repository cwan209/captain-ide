// Exploratory HS167 (12/25): a task whose version was picked from an eval took no message once it was
// done, and opened again it got an agent on another model that was told only the bare brief: not that
// the work was there, nor that it had passed.
import { existsSync, readFileSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { live, node, setIntent, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const told = (w: World, task: string): string[] => {
  const f = join(dirname(w.home), 'told', task);
  return existsSync(f) ? readFileSync(f, 'utf8').split('\n=====\n').filter(Boolean) : [];
};
const ordinary = async (w: World, task: string) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${task}`).items.filter(
    (r) => r.role === 'worker' && !r.trialId,
  );

/**
 * A done task with version 1 (sonnet) picked, whose next worker writes down what it is told. With
 * `began`, a worker had begun it before the eval, and was stopped.
 */
async function picked(began = false) {
  const agents = { worker: 'trial-then-writes-back', verifier: 'verify-pass' };
  const w = await world({ agents });
  const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
  if (began) {
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id} --model opus`;
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await w.capJson`run stop ${run.id} --yes`;
    await until('it to stop', async () => (await ordinary(w, task.id)).every((r) => !live(r)));
    rmSync(join(dirname(w.home), 'told', task.id));
  }
  const { trial } = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'}`;
  const id = trial?.id ?? '';
  const show = async () => w.capJson<{ state: string }>`trial show ${id}`;
  await until('the trial', async () => (await show()).state === 'done', 45_000);
  await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'fine'}`;
  await until('done', async () => (await node(w, task.id)).intent === 'done');
  return { w, id: task.id, run: (await node(w, task.id)).pickedRunId ?? '' };
}

describe.skipIf(!realDaemonAvailable())(
  'a version picked from an eval',
  { timeout: 120_000 },
  () => {
    test('opened again: the next agent knows that the work is there, and keeps its model', async () => {
      const { w, id } = await picked();
      await setIntent(w, id, 'todo');
      const { run } = await w.capJson<{ run: Run }>`run start ${id}`;
      expect(run.model).toBe('sonnet');
      await until('the work', () => Promise.resolve(told(w, id).length === 1));
      const said = told(w, id)[0] ?? '';
      expect(said).toMatch(/^write allowed/);
      expect(said).toContain('This task is open again');
      expect(existsSync(join(run.cwd, 'work.txt'))).toBe(true);
    });

    test('takes a question once it is done, and work with a message after that', async () => {
      const { w, id, run } = await picked();
      await w.capJson`run send ${run} --text ${'why so?'}`;
      await until('the answer', () => Promise.resolve(told(w, id).length === 1));
      expect(told(w, id)[0]).toMatch(/^write refused/);
      expect(told(w, id)[0]).toContain('why so?');
      expect((await node(w, id)).intent).toBe('done');

      await setIntent(w, id, 'todo');
      await w.capJson`run send ${run} --text ${'and a test'}`;
      await until('the work', () => Promise.resolve(told(w, id).length === 2));
      expect(told(w, id)[1]).toMatch(/^write allowed/);
      expect(told(w, id)[1]).toContain('and a test');
      expect((await ordinary(w, id)).filter(live)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Exploratory HS170 (12/25): the comments waited for a next agent, no check read them, and a
    // reply in a thread reached nobody.
    test.each([false, true])(
      'hears a comment on its code, a check too, and then a reply (a worker before the eval: %s)',
      async (began) => {
        const { w, id, run } = await picked(began);
        expect((await node(w, id)).currentRunId).toBeNull();
        const on = { path: 'work.txt', side: 'new', line: 1, endLine: 1, quote: 'work' };
        const one = JSON.stringify([{ ...on, body: 'rename this' }]);
        const out = await w.capJson<{
          to: string;
          runId: string;
          threads: { id: string }[];
        }>`comment review ${id} --comments ${one}`;
        expect(out).toMatchObject({ to: 'agent', runId: run });
        await until('the comment', () => Promise.resolve(told(w, id).length === 1));
        expect(told(w, id)[0]).toMatch(/^write allowed/);
        expect(told(w, id)[0]).toContain('rename this');
        expect((await ordinary(w, id)).find(live)?.model).toBe('sonnet');
        const { items } = await w.capJson<{ items: { text: string }[] }>`task history ${id}`;
        const said = items.filter((i) => i.text.includes('comment on work.txt:1: rename this'));
        expect(said).toHaveLength(1);

        await setIntent(w, id, 'done');
        await until('it to stop', async () => (await ordinary(w, id)).every((r) => !live(r)));
        await w.capJson`comment reply ${out.threads[0]?.id ?? ''} --body ${'and why?'}`;
        await until('the reply', () => Promise.resolve(told(w, id).length === 2));
        expect(told(w, id)[1]).toContain('and why?');
      },
    );
  },
);
