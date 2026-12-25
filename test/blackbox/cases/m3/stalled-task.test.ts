// A task must not stand still in silence (health review 12/22, exploratory D4): when nothing works
// on it, checks it or waits for it and no card says so, the daemon files one. Rust only.
import { renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import {
  approve,
  approvedTree,
  child,
  node,
  release,
  setIntent,
  sleep,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

const start = (verifier = 'verify-pass', worker = 'gated-commit') =>
  world({
    agents: { worker, leader: 'idle', verifier },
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

describe.skipIf(!realDaemonAvailable())('a task that stands still', { timeout: 120_000 }, () => {
  // Exploratory R3 (12/22): one card per subtask while the dependencies of the first were being
  // installed, which may take 10 minutes.
  test('agents whose worktrees take long to prepare, and those behind them: no card', async () => {
    const w = await start();
    writeFileSync(
      join(w.home, 'config.json'),
      JSON.stringify({ setup: { repos: { [w.repo]: ['sleep 4'] } } }),
    );
    const { root, kids } = await approvedTree(w, ['A', 'B', 'C']);
    await approve(w, root);
    let told: string[] = [];
    await until('all workers', async () => {
      told = told.concat((await openAsks(w)).map((a) => a.body));
      const now = await Promise.all(Object.values(kids).map((t) => working(w, t.id)));
      return now.every(Boolean);
    });
    expect(told).toEqual([]);
  }, 60_000);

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

  // Exploratory test 12/23: the same card came back without a word of what went wrong.
  test('its worker cannot go on: the next card says why, and works once that is settled', async () => {
    const w = await start();
    const id = await startedTask(w);
    const [run] = await workers(w, id);
    await crash(w, id);
    const goOn = async (says: RegExp) => {
      const card = async () => (await openAsks(w)).find((a) => says.test(a.body));
      await until('a card', async () => (await card()) !== undefined);
      await w.capJson`ask answer ${(await card())?.id ?? ''} --text ${'Go on'}`;
    };
    const git = join(w.repo, '.git');
    rmSync(run?.cwd ?? '', { recursive: true });
    renameSync(git, `${git}-away`);
    await goOn(/ended without handing it over\. Let it go on/);
    await until('the reason', async () =>
      (await openAsks(w)).some((a) => a.body.includes(' It could not go on: ')),
    );
    renameSync(`${git}-away`, git);
    await goOn(/ It could not go on: .+ Let it go on/);
    await until('the worker to work', () => working(w, id));
    expect(await openAsks(w)).toEqual([]);
  });

  // Exploratory test 12/23: the draft stood there for good, with no plan to approve and no card.
  test('the leader died before its plan was ready: a card, and it goes on from there', async () => {
    const w = await start();
    const { task } = await w.capJson<{ task: Task }>`task new ${'Plan a thing'} --phase draft`;
    const leaders = async () =>
      (await w.capJson<{ items: Run[] }>`run list`).items.filter((r) => r.taskId === task.id);
    const up = (r: Run) => r.state === 'idle' || r.state === 'working';
    await w.capJson`run start ${task.id} --role leader`;
    await until('the leader', async () => (await leaders()).some(up));
    const [run] = await leaders();
    const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run?.id)?.pid;
    if (pid === undefined) throw new Error('no leader process');
    process.kill(pid, 'SIGKILL');
    const card = async () =>
      (await openAsks(w)).find((a) =>
        a.body.includes('its leader ended before its plan was ready.'),
      );
    await until('a card', async () => (await card()) !== undefined);
    await w.capJson`ask answer ${(await card())?.id ?? ''} --text ${'Go on'}`;
    await until('the leader again', async () =>
      (await leaders()).some((r) => r.id !== run?.id && up(r)),
    );
    expect(await card()).toBeUndefined();
  });

  // Exploratory test 12/25: what the person added there waited for good, and nobody was told.
  test('a subtask its agent set blocked got subtasks: a card, and "Go on" starts them', async () => {
    const w = await start('verify-pass', 'blocks-task');
    const { root, kids } = await approvedTree(w, ['A']);
    const a = kids['A']?.id ?? '';
    await approve(w, root);
    await until('A to be blocked', async () => (await node(w, a)).intent === 'blocked');
    const b = await child(w, a, 'B', ['--phase', 'approved']);
    const card = async () =>
      (await openAsks(w)).find((x) =>
        x.body.includes('an agent set it blocked, so it does not go on.'),
      );
    await until('a card', async () => (await card()) !== undefined);
    expect(await card()).toMatchObject({ taskId: a, routeTo: 'user', options: ['Go on'] });
    expect(await workers(w, b.id)).toEqual([]);
    await w.capJson`ask answer ${(await card())?.id ?? ''} --text ${'Go on'}`;
    await until('B to start', async () => (await workers(w, b.id)).length > 0);
    expect(await card()).toBeUndefined();
  });

  // Exploratory test 12/25: the button did nothing, since no agent is started on a blocked task.
  test('a subtask set blocked whose agent died: "Go on" gets the agent going again', async () => {
    const w = await start('verify-pass', 'blocks-task');
    const { root, kids } = await approvedTree(w, ['A']);
    const a = kids['A']?.id ?? '';
    await approve(w, root);
    await until('A to be blocked', async () => (await node(w, a)).intent === 'blocked');
    const [run] = await workers(w, a);
    const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run?.id)?.pid;
    if (pid === undefined) throw new Error('no worker process');
    process.kill(pid, 'SIGKILL');
    const card = async () =>
      (await openAsks(w)).find((x) => x.body.includes('its agent ended without handing it over.'));
    await until('a card', async () => (await card()) !== undefined);
    await w.capJson`ask answer ${(await card())?.id ?? ''} --text ${'Go on'}`;
    await until('its agent again', async () =>
      (await workers(w, a)).some((r) => r.resumedFrom === run?.id),
    );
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
});
