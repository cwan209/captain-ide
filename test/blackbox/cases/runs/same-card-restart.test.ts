// Mac mini 12/22: what the daemon had told was in memory only, so every restart told it again: one
// more card for the same quiet worker, or its leader told once more, and two or three turns each time.
import { rmSync } from 'node:fs';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 40_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const inputs = (w: World, text: string): number =>
  w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(text)).length;

const cards = async (w: World, task: string, kind: Ask['kind']): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task}`).items.filter(
    (a) => a.kind === kind && a.state === 'open',
  );

/** Restarts the daemon three times; each time `run` is idle again before the next. */
async function restarts(w: World, run: string): Promise<string> {
  let id = run;
  for (const how of ['stop', 'kill9', 'stop'] as const) {
    await w.daemon[how]();
    await w.daemon.start();
    const next = (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.find(
      (r) => r.resumedFrom === id,
    );
    expect(next).toBeDefined();
    id = next?.id ?? '';
    await w.capJson`wait --any ${id}:idle --timeout 30s`;
    // Long enough for a reminder, the turn after it, and the card that would follow.
    await new Promise((r) => setTimeout(r, 2500));
  }
  return id;
}

describe.skipIf(!realDaemonAvailable())(
  'what was told before a restart is not told again',
  { timeout: 180_000 },
  () => {
    test('a worker that stopped without handing over keeps its one card and spends no turn', async () => {
      const w = await world({
        agents: { worker: 'says-done' },
        env: { CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Count lines'} --brief ${'b'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the card', async () => (await cards(w, task.id, 'stuck')).length === 1);

      const last = await restarts(w, run.id);
      expect(await cards(w, task.id, 'stuck')).toMatchObject([{ runId: last, routeTo: 'user' }]);
      expect(inputs(w, 'is still todo')).toBe(1);
      expect(inputs(w, 'your session was resumed')).toBe(0);

      // A card from a daemon that kept nothing beside it: the worker still waits.
      await w.daemon.stop();
      rmSync(`${w.home}/runs/${last}/handover.json`);
      await w.daemon.start();
      await new Promise((r) => setTimeout(r, 6000));
      const [card, more] = await cards(w, task.id, 'stuck');
      expect([card?.runId === last, more]).toEqual([false, undefined]);
      expect(inputs(w, 'your session was resumed')).toBe(0);

      // It still answers.
      await w.capJson`run send ${card?.runId ?? ''} --text ${'which file?'}`;
      await until('the message', () => Promise.resolve(inputs(w, 'which file?') === 1));
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // The check failed, its worker was told and stopped.
    test('a failed check nobody mends keeps its one card', async () => {
      const w = await world({
        agents: { worker: 'complete-task', verifier: 'verify-partial' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Count lines'} --brief ${'b'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the card', async () => (await cards(w, task.id, 'verify_fail')).length === 1);

      await restarts(w, run.id);
      const [card, more] = await cards(w, task.id, 'verify_fail');
      expect([card?.body.includes('Its last words'), more]).toEqual([true, undefined]);
      expect(await cards(w, task.id, 'stuck')).toEqual([]);
    });

    test('its leader is told once', async () => {
      const w = await world({
        agents: { leader: 'answers-each', worker: 'says-done' },
        env: { CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Notes'} --brief ${'b'}`;
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Write notes'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      await w.capJson`run start ${root.id} --role leader`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the leader told', () =>
        Promise.resolve(inputs(w, 'ended its turn twice') === 1),
      );
      await new Promise((r) => setTimeout(r, 1500));

      await restarts(w, run.id);
      expect(inputs(w, 'ended its turn twice')).toBe(1);
      expect(inputs(w, 'is still todo')).toBe(1);
      expect(await cards(w, task.id, 'stuck')).toEqual([]);
    });

    test('a worker that waits for an answer is not told to go on, and gets the answer', async () => {
      const w = await world({
        agents: { worker: 'asks-and-stops' },
        env: { CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Name it'} --brief ${'b'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the question', async () => (await cards(w, task.id, 'question')).length === 1);
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      await restarts(w, run.id);
      expect(inputs(w, 'your session was resumed')).toBe(0);
      expect(inputs(w, 'is still todo')).toBe(0);
      const [q] = await cards(w, task.id, 'question');
      await w.capJson`ask answer ${q?.id ?? ''} --text ${'notes.txt'}`;
      await until('the answer', () => Promise.resolve(inputs(w, 'notes.txt') === 1));
    });
  },
);
