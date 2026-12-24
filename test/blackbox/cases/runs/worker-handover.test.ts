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

  // Exploratory C20 (12/23): turns are looked at in batches, so the card about the worker came
  // after the cancel had stopped it, and stayed in Needs you.
  test.each(['cancelled', 'blocked'])(
    'no card about a worker whose tree the person just set %s',
    async (intent) => {
      const w = await world({
        agents: { worker: 'says-done' },
        env: { CAPTAIN_WORKER_HANDOVER: '1' },
      });
      const { root, part } = await tree(w);
      const { run } = await w.capJson<{ run: Run }>`run start ${part.id}`;
      await until('the reminder', () =>
        Promise.resolve(inputsOf(w, run.id).some((t) => t.includes('is still todo'))),
      );
      await w.capJson`task set ${root.id} --intent ${intent} --expect-version ${String(root.version)}`;
      await new Promise((r) => setTimeout(r, 5000));
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${part.id}`;
      expect(items.filter((a) => a.state === 'open')).toEqual([]);
    },
  );

  // Desktop dogfood #594: a 直接跑 task's worker logged its result and sat idle for good. Only a
  // worker the person talks to in its terminal is left alone (unit-tested in the scheduler).
  test("a main task's worker nobody spoke to that stops quietly is reminded, then the person asked", async () => {
    const w = await world({
      agents: { worker: 'says-done', verifier: 'verify-pass' },
      env: { CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Count lines'} --brief ${'b'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the reminder', () =>
      Promise.resolve(inputsOf(w, run.id).some((t) => t.includes('is still todo'))),
    );
    const stuck = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.filter(
        (a) => a.kind === 'stuck' && a.state === 'open',
      );
    await until('a stuck ask for the person', async () => (await stuck()).length === 1);
    expect((await stuck())[0]).toMatchObject({ routeTo: 'user' });

    // Real Claude, 12/23: the command on the card failed, and its repaired form checked nothing.
    const command = /`capi (task [^`]+)`/.exec((await stuck())[0]?.body ?? '')?.[1] ?? '';
    expect((await w.capArgv(command.split(' '))).code).toBe(0);
    await until('the check to end', async () =>
      Promise.resolve(
        (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done',
      ),
    );
    expect(await stuck()).toEqual([]);
  });

  // Round 8 with real Claude (12/24): "drop it" on a card, and 13 s later a red card that the task
  // was not finished.
  test('a worker told to drop the work closes its task, and no card follows', async () => {
    const w = await world({
      agents: { worker: 'asks-then-drops' },
      env: { CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Start faster'} --brief ${'b'}`;
    await w.capJson`run start ${task.id}`;
    const open = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.filter(
        (a) => a.state === 'open',
      );
    await until('the question', async () => (await open()).length === 1);
    await w.capJson`ask answer ${(await open())[0]?.id ?? ''} --text ${'Drop it'}`;
    await until('the task to be cancelled', async () =>
      Promise.resolve(
        (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'cancelled',
      ),
    );
    await new Promise((r) => setTimeout(r, 4000));
    expect(await open()).toEqual([]);
  });

  // Fixed in the Rust daemon only: the TS daemon is frozen (V2-RUST, bug fixes only if Luke asks).
  test("a main task's worker that stops after a denied permission is reminded, then the person asked (#251)", async () => {
    const w = await world({
      agents: { worker: 'ask-permission' },
      env: { CAPTAIN_WORKER_HANDOVER: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Write denied.txt'} --brief ${'b'} --acceptance ${'a'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const open = async (kind: string) =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.filter(
        (a) => a.kind === kind && a.state === 'open',
      );
    let ask: Ask | undefined;
    await until(
      'the first permission',
      async () => (ask = (await open('permission'))[0]) !== undefined,
    );
    await w.capJson`ask decide ${ask?.id ?? ''} --decision allow`;
    await until(
      'the second permission',
      async () => (ask = (await open('permission'))[0]) !== undefined,
    );
    await w.capJson`ask decide ${ask?.id ?? ''} --decision deny --message ${'not outside the worktree'}`;
    await until('the reminder', () =>
      Promise.resolve(inputsOf(w, run.id).some((t) => t.includes('is still todo'))),
    );
    await until('a stuck ask for the person', async () => (await open('stuck')).length === 1);
    expect((await open('stuck'))[0]).toMatchObject({ routeTo: 'user' });
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Luke 12/21: a cleanup the sandbox stopped must reach the person as not done, with the reason.
  test('a worker that sets its task blocked puts its reason in Needs you at once', async () => {
    const w = await world({
      agents: { worker: 'blocks-task' },
      env: { CAPTAIN_WORKER_HANDOVER: '1', CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Free space'} --brief ${'b'} --acceptance ${'a'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const stuck = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.filter(
        (a) => a.kind === 'stuck' && a.state === 'open',
      );
    await until('the card', async () => (await stuck()).length === 1);
    expect((await stuck())[0]).toMatchObject({ routeTo: 'user', runId: run.id });
    expect((await stuck())[0]?.body).toContain('nothing was freed');
    expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('blocked');
    // The worker still sits at its prompt; the task must not read as running.
    await until(
      'the task to show blocked',
      async () =>
        (await w.capJson<{ task: { displayState: string } }>`task get ${task.id}`).task
          .displayState === 'blocked',
    );
    expect(inputsOf(w, run.id).some((t) => t.includes('is still todo'))).toBe(false);

    // Mac mini 12/22: a restart closed the card, and the resumed worker, idle, never raised it
    // again: the task stayed blocked with nobody asked.
    const body = (await stuck())[0]?.body;
    await w.daemon.stop();
    await w.daemon.start();
    const resumed = async () =>
      (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.find(
        (r) => r.resumedFrom === run.id,
      );
    await until('the worker resumed', async () => (await resumed()) !== undefined);
    await until('its card', async () => (await stuck()).length === 1);
    expect((await stuck())[0]).toMatchObject({ routeTo: 'user', runId: (await resumed())?.id });
    expect((await stuck())[0]?.body).toContain('nothing was freed');
    expect((await stuck())[0]?.body).not.toBe(body);

    // Exploratory HS83 (12/23): told how to go on after the restart, it stopped once more, still
    // blocked. The block was set by the run from before, so nobody was told.
    const before = (await stuck())[0]?.id;
    await w.capJson`run send ${(await resumed())?.id ?? ''} --text ${'try once more'}`;
    await until('a new card', async () => {
      const [card] = await stuck();
      return card !== undefined && card.id !== before;
    });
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
