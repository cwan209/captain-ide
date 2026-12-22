// Exploratory P27 (12/22): the task's criteria changed after its trial, and a picked variant that had
// passed the old ones was done and landed on main without meeting the new. Rust only: the TS daemon
// is frozen.
import type { Ask, Run, Task, Verdict } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';
import { doneTrial, git, verifyWith } from './done-trial.ts';

afterEach(closeAllWorlds);

const get = async (w: World, id: string) => (await w.capJson<{ task: Task }>`task get ${id}`).task;
const verifiers = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === id && r.role === 'verifier',
  ).length;
const onMain = (w: World) => git(w.repo, 'ls-tree', '--name-only', 'main');
const history = async (w: World, id: string) => JSON.stringify(await w.capJson`task history ${id}`);

/** No PR host: a task that is done lands on main by itself. */
async function start(verifier: string): Promise<World> {
  const w = await world({
    agents: { worker: 'trial-work', verifier },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  git(w.repo, 'remote', 'remove', 'origin');
  return w;
}

async function reword(w: World, id: string, criteria: string): Promise<void> {
  const { version } = await get(w, id);
  await w.capJson`task set ${id} --acceptance ${criteria} --expect-version ${version}`;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a pick after the criteria changed',
  { timeout: 240_000 },
  () => {
    test.each(['approved', 'draft'])('is verified again, then lands (%s task)', async (phase) => {
      const w = await start('verify-pass');
      const { task, id } = await doneTrial(w, phase);
      const before = await verifiers(w, task.id);
      await reword(w, task.id, 'work.txt exists and says who wrote it');
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'passed'}`;
      await until('it to land', () => Promise.resolve(onMain(w).includes('work.txt')), 60_000);
      expect(await get(w, task.id)).toMatchObject({ intent: 'done', phase: 'approved' });
      expect(await verifiers(w, task.id)).toBe(before + 1);
      const [newest] = (await w.capJson<{ items: Verdict[] }>`verdict list ${task.id}`).items;
      expect(newest?.verifierRunId).toBeTruthy();
      expect(await history(w, task.id)).toContain('changed after the trial began');
    });

    test('that does not meet the new ones goes back to work and does not land', async () => {
      const w = await start('verify-pass');
      const { task, id } = await doneTrial(w);
      await reword(w, task.id, 'there is a LICENSE file');
      verifyWith(w, 'test -f LICENSE');
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'passed'}`;
      const asks = async () => (await w.capJson<{ items: Ask[] }>`ask list`).items;
      await until('the failed check', async () =>
        (await asks()).some((a) => a.kind === 'verify_fail'),
      );
      expect((await get(w, task.id)).intent).toBe('todo');
      expect(onMain(w)).not.toContain('work.txt');
      expect(git(w.repo, 'branch', '--list', `captain/${task.id}`)).not.toBe('');
    });

    test('a variant that failed the old ones can pass the new', async () => {
      const w = await start('verify-pass');
      const { task, id } = await doneTrial(w, 'approved', 'test -f missing.txt');
      await reword(w, task.id, 'there is a work.txt');
      verifyWith(w, 'test -f work.txt');
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'good enough now'}`;
      await until('it to land', () => Promise.resolve(onMain(w).includes('work.txt')), 60_000);
      expect((await get(w, task.id)).intent).toBe('done');
    });

    test('a changed title leaves the pick as it was: no second check', async () => {
      const w = await start('verify-pass');
      const { task, id } = await doneTrial(w);
      const before = await verifiers(w, task.id);
      const { version } = await get(w, task.id);
      await w.capJson`task set ${task.id} --title ${'Greet people'} --expect-version ${version}`;
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'passed'}`;
      expect((await get(w, task.id)).intent).toBe('done');
      expect(await verifiers(w, task.id)).toBe(before);
    });
  },
);
