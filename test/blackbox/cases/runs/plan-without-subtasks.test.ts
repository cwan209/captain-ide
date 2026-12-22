// Exploratory test Y2 (12/22, real Claude 5 of 5): a plan its leader kept whole, with no subtasks, was
// approved and nothing ever started, while the task read as running. Now the planning leader ends and
// one worker does the task, as for a small draft nobody planned; a task already stuck starts after
// the upgrade's restart. Rust only: the TS daemon has no planning leaders.
import { execFileSync } from 'node:child_process';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

type Node = Task & { displayState: string };
const get = async (w: World, id: string) => (await w.capJson<{ task: Node }>`task get ${id}`).task;
const runs = async (w: World, id: string, role: Run['role']) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${id}`).items.filter(
    (r) => r.role === role,
  );
const sha = (w: World, ref: string) =>
  execFileSync('git', ['rev-parse', ref], { cwd: w.repo, encoding: 'utf8' }).trim();

/** A draft its leader planned without subtasks and submitted; the leader waits at its prompt. */
async function planned(w: World): Promise<{ id: string; leader: string }> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Typo'} --phase draft --brief ${'fix it'} --acceptance ${'fixed'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id} --role leader`;
  await until('the plan in Needs you', async () =>
    (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items.some(
      (a) => a.kind === 'plan_review' && a.state === 'open',
    ),
  );
  await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
  return { id: task.id, leader: run.id };
}

const approve = async (w: World, id: string) =>
  w.capJson`plan approve ${id} --expect-version ${(await get(w, id)).version}`;

const agents = { leader: 'leader-plans-whole', worker: 'commit-task', verifier: 'verify-pass' };
const auto = { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' };

/** One worker did it, it passed its check, and it is on main; no agent is left. */
async function landed(w: World, id: string): Promise<void> {
  await until('the task to be done', async () => (await get(w, id)).intent === 'done');
  const branch = `captain/${id}`;
  await until('it to land on main', () => Promise.resolve(sha(w, 'main') === sha(w, branch)));
  expect(
    execFileSync('git', ['ls-tree', '--name-only', 'main'], { cwd: w.repo, encoding: 'utf8' }),
  ).toContain(`${id}.txt`);
  expect(await runs(w, id, 'worker')).toHaveLength(1);
  expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  expect((await checkInvariants(w)).violations).toEqual([]);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a plan without subtasks',
  { timeout: 180_000 },
  () => {
    test('approved: its leader ends, one worker does it, and it lands', async () => {
      const w = await world({ agents, env: { ...auto, CAPTAIN_SCHEDULER: '1' } });
      const { id, leader } = await planned(w);
      expect(await runs(w, id, 'worker')).toEqual([]);
      await approve(w, id);
      await landed(w, id);
      // Ended as a job done, not killed; and no second one was started for a tree that is none.
      expect((await runs(w, id, 'leader')).map((r) => [r.id, r.state])).toEqual([
        [leader, 'exited'],
      ]);
    });

    test.each([
      ['its leader waiting', false],
      ['its leader stopped by hand', true],
    ])('already stuck, %s: starts after a restart', async (_, stopLeader) => {
      // Not started by the scheduler: what an older version left behind.
      const env = { ...auto, CAPTAIN_SCHEDULER: '0' };
      const w = await world({ agents, env });
      const { id, leader } = await planned(w);
      await approve(w, id);
      if (stopLeader) await w.capJson`run stop ${leader} --yes`;
      await new Promise((r) => setTimeout(r, 1000));
      expect(await runs(w, id, 'worker')).toEqual([]);

      await w.daemon.stop();
      await w.daemon.start({ CAPTAIN_SCHEDULER: '1' });
      await landed(w, id);
      const live = (await runs(w, id, 'leader')).filter(
        (r) => !['exited', 'killed', 'interrupted'].includes(r.state),
      );
      expect(live).toEqual([]);
    });
  },
);
