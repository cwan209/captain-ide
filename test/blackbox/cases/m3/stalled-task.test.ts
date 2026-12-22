// A task must not stand still in silence (health review 12/22, exploratory D4): when nothing works
// on it, checks it or waits for it and no card says so, the daemon files one. Rust only.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, release, setIntent, sleep, until, workers, working } from './live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

const start = (verifier = 'verify-pass') =>
  world({
    agents: { worker: 'gated-commit', verifier },
    env: {
      CAPTAIN_AUTO_VERIFY: '1',
      CAPTAIN_SCHEDULER: '1',
      CAPTAIN_STALL_WATCH: '1',
      CAPTAIN_STALL_SECONDS: '2',
    },
  });

async function startedTask(w: World): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Write a file'} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('the worker to work', () => working(w, task.id));
  return task.id;
}

/** The worker's process dies by itself, as when the system runs out of memory. */
async function crash(w: World, id: string): Promise<void> {
  const run = (await workers(w, id)).find((r) => r.state === 'working');
  const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run?.id)?.pid;
  if (pid === undefined) throw new Error('no worker process');
  process.kill(pid, 'SIGKILL');
  await until('the run to end', async () =>
    (await workers(w, id)).every((r) => r.state === 'exited'),
  );
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a task that stands still',
  { timeout: 120_000 },
  () => {
    test('its worker died: one card, which closes when it is started again', async () => {
      const w = await start();
      const id = await startedTask(w);
      await sleep(4000);
      expect(await openAsks(w)).toEqual([]); // at work, however long it takes
      await crash(w, id);
      await until('a card', async () => (await openAsks(w)).length > 0);
      await sleep(4000);
      const cards = await openAsks(w);
      expect(cards).toHaveLength(1);
      expect(cards[0]).toMatchObject({ kind: 'stuck', taskId: id, routeTo: 'user' });
      expect(cards[0]?.body).toMatch(/^Nothing is moving "Write a file" \(\w+\): its agent ended/);

      await w.capJson`run start ${id}`;
      await until('the card to close', async () => (await openAsks(w)).length === 0);
      await until('the worker to work', () => working(w, id));
      release(w, id);
      await until('done', async () => (await node(w, id)).intent === 'done', 60_000);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Exploratory D13.
    test('archived during its check and restored: one card, and it can be verified again', async () => {
      const w = await start('verify-gated');
      const id = await startedTask(w);
      release(w, id);
      await until('a verifier', async () =>
        (await w.capJson<{ items: Run[] }>`run list`).items.some(
          (r) => r.role === 'verifier' && r.state === 'working',
        ),
      );
      await w.capJson`task archive ${id} --stop-runs --yes`;
      await sleep(4000);
      expect(await openAsks(w)).toEqual([]);
      await w.capJson`task unarchive ${id}`;
      await until('a card', async () => (await openAsks(w)).length > 0);
      const [card] = await openAsks(w);
      expect(card?.body).toMatch(
        /^Nothing is moving "Write a file" \(\w+\): it waits for its check/,
      );
      release(w, `verify-${id}`);
      await w.capJson`task verify ${id}`;
      await until('done', async () => (await node(w, id)).intent === 'done', 60_000);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('paused, or stopped by the person: no card', async () => {
      const w = await start();
      const paused = await startedTask(w);
      await setIntent(w, paused, 'blocked');
      const stopped = await startedTask(w);
      const [run] = await workers(w, stopped);
      await w.capJson`run stop ${run?.id ?? ''} --yes`;
      await sleep(6000);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
