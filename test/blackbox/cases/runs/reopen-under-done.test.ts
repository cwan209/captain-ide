// #254 (v2 dogfood A-5): reopening a subtask under a finished tree left the root ✅ and nothing
// scheduled the subtask. A done task can't hold open work: reopening reopens its done ancestors, and
// the scheduler picks the subtask up again.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;
const setIntent = async (w: World, id: string, intent: string) => {
  const t = await getTask(w, id);
  await w.capJson`task set ${id} --intent ${intent} --expect-version ${t.version}`;
};
const runsOf = async (w: World, id: string, role: Run['role']) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.filter(
    (r) => r.taskId === id && r.role === role,
  );

// Rust daemon only: the TS packages are frozen.
describe.skipIf(!realDaemonAvailable())(
  'reopening work under a finished tree',
  { timeout: 120_000 },
  () => {
    test('reopening a subtask reopens the done root and the subtask runs again', async () => {
      const w = await world({
        agents: { worker: 'commit-task', leader: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new ${'wordcount --json'} --phase draft`;
      const { task: a } = await w.capJson<{
        task: Task;
      }>`task new ${'tests'} --parent ${root.id} --brief ${'do it'} --acceptance ${'done'}`;
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      await until('a to be handed over', async () => (await getTask(w, a.id)).intent === 'verify');
      await setIntent(w, a.id, 'done');
      await setIntent(w, root.id, 'done');
      expect(await runsOf(w, a.id, 'worker')).toHaveLength(1);
      expect(await runsOf(w, root.id, 'leader')).toHaveLength(1);
      // The finished tree's leader is stopped, as in the dogfood run.
      await until('the leader to stop', async () =>
        (await runsOf(w, root.id, 'leader')).every((r) => ['killed', 'exited'].includes(r.state)),
      );

      await setIntent(w, a.id, 'todo');
      expect((await getTask(w, root.id)).intent).toBe('todo');
      // The scheduler starts it again, and the tree gets a leader
      // again to merge and verify. Once: a later pass starts neither again.
      await until('a to run again', async () => (await runsOf(w, a.id, 'worker')).length === 2);
      await until('a new leader', async () => (await runsOf(w, root.id, 'leader')).length === 2);
      await new Promise((r) => setTimeout(r, 1500));
      expect(await runsOf(w, a.id, 'worker')).toHaveLength(2);
      expect(await runsOf(w, root.id, 'leader')).toHaveLength(2);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Real use, 12/25: the check of the whole failed, its leader had a new worker mend a finished
    // subtask, which kept its tick, and a card said that nobody had taken it up.
    test('a new worker on a finished subtask takes it up again, and its work is checked', async () => {
      const w = await world({ agents: { worker: 'complete-task' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'wordcount'}`;
      const { task: a } = await w.capJson<{ task: Task }>`task new ${'tests'} --parent ${root.id}`;
      await setIntent(w, a.id, 'done');
      await w.capJson`run start ${a.id} --brief ${'mend two comments'}`;
      expect((await getTask(w, a.id)).intent).not.toBe('done');
      await until('it to be handed over', async () => (await getTask(w, a.id)).intent === 'verify');
      expect(await runsOf(w, a.id, 'worker')).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
