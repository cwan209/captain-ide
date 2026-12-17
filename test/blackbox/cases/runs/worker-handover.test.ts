// #183 (Mac mini 12/17): a worker that ends its turn with its subtask still todo, asking nothing, is
// reminded once; if it stops again the same way, its leader is told, or the person when the tree
// has no live leader. Nothing loops.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const inputsOf = (w: World, runId: string): string[] => {
  const log = w.agentLog();
  const pids = new Set(
    log.filter((e) => e.t === 'start' && e['runId'] === runId).map((e) => e.pid),
  );
  return log.filter((e) => e.t === 'input' && pids.has(e.pid)).map((e) => String(e['text']));
};

async function tree(w: World): Promise<{ root: Task; part: Task }> {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'Notes'} --brief ${'b'}`;
  const { task: part } = await w.capJson<{
    task: Task;
  }>`task new ${'Write notes'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
  return { root, part };
}

describe.skipIf(!realDaemonAvailable())('worker handover', { timeout: 90_000 }, () => {
  test('a worker that stops without handing over is reminded, then its leader is told', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'says-done' },
      env: { CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { root, part } = await tree(w);
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    const { run: worker } = await w.capJson<{ run: Run }>`run start ${part.id}`;

    await until('the reminder', () =>
      Promise.resolve(inputsOf(w, worker.id).some((t) => t.includes('is still todo'))),
    );
    await until('the leader to be told', () =>
      Promise.resolve(inputsOf(w, leader.id).some((t) => t.includes('ended its turn twice'))),
    );
    // Once each: later quiet turns send nothing more.
    await w.capJson`run send ${worker.id} --text ${'anything new?'}`;
    await new Promise((r) => setTimeout(r, 1500));
    expect(inputsOf(w, worker.id).filter((t) => t.includes('is still todo'))).toHaveLength(1);
    expect(inputsOf(w, leader.id).filter((t) => t.includes('ended its turn twice'))).toHaveLength(
      1,
    );
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('without a live leader the person gets one stuck ask', async () => {
    const w = await world({
      agents: { worker: 'says-done' },
      env: { CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { part } = await tree(w);
    await w.capJson`run start ${part.id}`;
    const stuck = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${part.id}`).items.filter(
        (a) => a.kind === 'stuck',
      );
    await until('a stuck ask', async () => (await stuck()).length === 1);
    expect((await stuck())[0]).toMatchObject({ routeTo: 'user', state: 'open' });
    expect((await stuck())[0]?.body).toMatch(/ended its turn twice/);
  });

  test('a worker that hands over hears nothing', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_WORKER_HANDOVER: '1', CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { part } = await tree(w);
    const { run } = await w.capJson<{ run: Run }>`run start ${part.id}`;
    await until(
      'the subtask to be done',
      async () => (await w.capJson<{ task: Task }>`task get ${part.id}`).task.intent === 'done',
    );
    expect(inputsOf(w, run.id).some((t) => t.includes('is still todo'))).toBe(false);
  });
});
