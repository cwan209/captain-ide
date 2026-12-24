// 1.71.0: a question with a clear recommendation does not hold up the work, and stays answerable
// after the task is done (real Claude, 12/24: a task stood still for ten minutes over one). An answer
// that differs then reaches Quoll, which can still change the work. Runs with CAPTAIN_BLACKBOX_REAL=1.
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const answers = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']))
    .filter((t) => t.includes('Answer to your question'));

/** A task that is done while its worker's question is still open. */
async function doneAndAsked() {
  const w = await world({
    agents: { captain: 'captain', worker: 'goes-on', verifier: 'verify-pass' },
  });
  await w.capJson`captain send ${'hello'}`;
  const { task } = await w.capJson<{ task: Task }>`task new Cache --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  const is = (intent: string) => async () =>
    (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === intent;
  await until('the hand-over', is('verify'));
  await w.capJson`task verify ${task.id}`;
  await until('the task to be done', is('done'));
  // What a finished task takes with it is closed a moment later.
  await new Promise((r) => setTimeout(r, 1500));
  const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
  const ask = items.find((a) => a.kind === 'question');
  if (ask === undefined) throw new Error('no question');
  return { w, task, ask };
}

describe.skipIf(!realDaemonAvailable())(
  'a question asked beside the work',
  { timeout: 90_000 },
  () => {
    test('outlives its task, and another answer reaches Quoll', async () => {
      const { w, task, ask } = await doneAndAsked();
      expect(ask).toMatchObject({ state: 'open', goesOnWith: 'One PR' });
      const told = () =>
        w.agentLog().some((e) => String(e['text']).includes('(made with "One PR")'));
      await until('Quoll to hear that it is still open', () => Promise.resolve(told()));
      await w.capJson`ask answer ${ask.id} --text ${'Two PRs'}`;
      await until('Quoll to hear it', () => Promise.resolve(answers(w).length > 0));
      expect(answers(w)).toHaveLength(1);
      expect(answers(w)[0]).toContain('went on with “One PR”');
      expect(answers(w)[0]).toContain(`t_${task.id.slice(-8)}`);
      expect(answers(w)[0]).toContain('Two PRs');
    });

    test('the answer it went on with starts nothing', async () => {
      const { w, ask } = await doneAndAsked();
      await w.capJson`ask answer ${ask.id} --text ${'One PR'}`;
      await new Promise((r) => setTimeout(r, 3000));
      expect(answers(w)).toEqual([]);
    });

    test('must go on with one of its options', async () => {
      const w = await world();
      const bad =
        await w.cap`ask create ${'Which?'} --route-to user --options A --options B --goes-on-with C`;
      expect(bad.code).not.toBe(0);
      expect(bad.stderr).toContain('is not one of the options');
      const { items } = await w.capJson<{ items: Ask[] }>`ask list`;
      expect(items).toEqual([]);
    });
  },
);
