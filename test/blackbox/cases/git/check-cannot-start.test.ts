// Exploratory G8 (12/22): the repository was moved away, or the task's branch deleted, while its
// worker ran. The worker handed over, the check could not start, and the task sat in verify with
// nothing but a line in daemon.log. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { mkdirSync, renameSync, rmdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

/** A task whose worker has committed and waits for `open` before it hands over. */
async function committed(w: World): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Write a file'} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until(
    'the worker to work',
    async () =>
      (await w.capJson<{ items: Run[] }>`run list`).items.some(
        (r) => r.taskId === task.id && r.state === 'working',
      ),
    30_000,
  );
  await sleep(1500);
  return task.id;
}

function open(w: World, gate: string): void {
  const gates = join(dirname(w.home), 'gates');
  mkdirSync(gates, { recursive: true });
  writeFileSync(join(gates, gate), '');
}

async function oneCard(w: World, id: string): Promise<Ask> {
  await until('a card', async () => (await openAsks(w)).length > 0, 30_000);
  await sleep(1000);
  const cards = await openAsks(w);
  expect(cards).toHaveLength(1);
  const [card] = cards;
  if (!card) throw new Error('no card');
  expect(card.taskId).toBe(id);
  expect(card.routeTo).toBe('user');
  expect(card.body).toMatch(/^Captain could not verify "Write a file": /);
  expect((await node(w, id)).intent).toBe('verify');
  return card;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a check that cannot start',
  { timeout: 120_000 },
  () => {
    const start = () =>
      world({
        agents: { worker: 'gated-commit', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
      });

    test('repository moved away: one card; moved back and verified again, it finishes', async () => {
      const w = await start();
      const id = await committed(w);
      renameSync(w.repo, `${w.repo}-moved`);
      mkdirSync(w.repo); // the test's own capi runs in it
      open(w, id);
      await oneCard(w, id);
      rmdirSync(w.repo);
      renameSync(`${w.repo}-moved`, w.repo);
      await w.capJson`task verify ${id}`;
      await until('done', async () => (await node(w, id)).intent === 'done', 60_000);
      expect(await openAsks(w)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('branch deleted: one card', async () => {
      const w = await start();
      const id = await committed(w);
      execFileSync('git', ['update-ref', '-d', `refs/heads/captain/${id}`], { cwd: w.repo });
      open(w, id);
      await oneCard(w, id);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
