// Exploratory test N5 (12/22, 18 of 18): starting one task twice at nearly the same time gave two live
// workers in one worktree. The check for a running worker and the new run's row were two steps, with
// the worktree made in between. Rust only: the TS daemon is frozen.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, setIntent, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const agents = { worker: 'idle', leader: 'idle' };

async function newTask(w: World, title: string): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'b'} --acceptance ${'a'}`;
  return task.id;
}

const workers = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${id}`).items.filter(
    (r) => r.role === 'worker',
  );

const start = (w: World, id: string, delay = 0) =>
  new Promise((r) => setTimeout(r, delay)).then(() => w.capArgv(['run', 'start', id, '--json']));

describe.skipIf(!realDaemonAvailable())('one worker per task', { timeout: 90_000 }, () => {
  test.each([
    ['six at once', [0, 0, 0, 0, 0, 0]],
    ['two 0.15 s apart', [0, 150]],
  ])('%s: one starts, the others are told who has it', async (_, delays) => {
    const w = await world({ agents });
    const id = await newTask(w, 'Race');
    const results = await Promise.all(delays.map((d) => start(w, id, d)));
    const [run, ...more] = await workers(w, id);
    expect(more).toEqual([]);
    expect(results.filter((r) => r.code === 0)).toHaveLength(1);
    for (const r of results.filter((x) => x.code !== 0)) {
      expect(`${r.stdout}${r.stderr}`).toContain(`already has a worker running (${run?.id ?? ''})`);
    }
    // The refused starts left the winner's worktree alone, and the task can be started again.
    await w.capJson`wait --any ${run?.id ?? ''}:working,idle --timeout 30s`;
    await w.capJson`run stop ${run?.id ?? ''} --yes`;
    expect((await start(w, id)).code).toBe(0);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Exploratory test 12/23: random starts left up to four live leaders on one task.
  test('two leaders at once: one starts, and another may once it has stopped', async () => {
    const w = await world({ agents });
    const id = await newTask(w, 'Lead');
    const lead = () => w.capArgv(['run', 'start', id, '--role', 'leader', '--json']);
    const results = await Promise.all([lead(), lead()]);
    expect(results.map((r) => r.code === 0).sort()).toEqual([false, true]);
    const { items } = await w.capJson<{ items: Run[] }>`run list --task-id ${id}`;
    const [run, ...more] = items.filter((r) => r.role === 'leader');
    expect(more).toEqual([]);
    const refused = results.find((r) => r.code !== 0);
    expect(`${refused?.stdout ?? ''}${refused?.stderr ?? ''}`).toContain(
      `already has a leader running (${run?.id ?? ''})`,
    );
    await w.capJson`wait --any ${run?.id ?? ''}:working,idle --timeout 30s`;
    await w.capJson`run stop ${run?.id ?? ''} --yes`;
    expect((await lead()).code).toBe(0);
  });

  test('other tasks, and a leader on the same task, still start beside it', async () => {
    const w = await world({ agents });
    const ids = [await newTask(w, 'One'), await newTask(w, 'Two')];
    const [one = '', two = ''] = ids;
    const results = await Promise.all([
      start(w, one),
      start(w, two),
      w.capArgv(['run', 'start', one, '--role', 'leader', '--json']),
    ]);
    expect(results.map((r) => r.code)).toEqual([0, 0, 0]);
  });

  // Exploratory test 12/23: the task stayed at verify, so handing it over changed nothing and nobody
  // checked it.
  test('a worker started on a task waiting for its check is checked when done', async () => {
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const id = await newTask(w, 'Again');
    await setIntent(w, id, 'verify');
    expect((await start(w, id)).code).toBe(0);
    await until('the task to be done', async () => (await node(w, id)).intent === 'done', 60_000);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
