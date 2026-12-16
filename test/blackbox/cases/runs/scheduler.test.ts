// #100 acceptance: a parent split into three subtasks runs its leaves on its own (§13).
// Fake workers hand each task to verification; the test plays the person who marks it done.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Node extends Task {
  currentRunId: string | null;
  displayState: string;
}

const node = async (w: World, id: string) => (await w.capJson<{ task: Node }>`task get ${id}`).task;

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

async function markDone(w: World, id: string): Promise<void> {
  await until(`${id} in verify`, async () => (await node(w, id)).intent === 'verify');
  const t = await node(w, id);
  await w.capJson`task set ${id} --intent done --expect-version ${t.version}`;
}

describe.skipIf(!realDaemonAvailable())('scheduler', { timeout: 120_000 }, () => {
  test('approve a plan → leaves run batch by batch → nothing starts twice', async () => {
    const w = await world({
      agents: { worker: 'complete-task' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_MAX_WORKERS: '2' },
    });
    const brief = 'do it';
    const acc = 'it is done';
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship it'} --phase draft`;
    const ids: Record<string, string> = {};
    for (const t of ['a', 'b', 'c']) {
      ids[t] = (
        await w.capJson<{
          task: Task;
        }>`task new ${t} --parent ${root.id} --brief ${brief} --acceptance ${acc}`
      ).task.id;
    }
    const [a, b, c] = [ids['a'] ?? '', ids['b'] ?? '', ids['c'] ?? ''];
    await w.capJson`task block ${a} ${c}`;
    await w.capJson`task block ${b} ${c}`;

    // Drafts never start.
    await new Promise((r) => setTimeout(r, 1000));
    expect((await node(w, a)).currentRunId).toBeNull();

    await w.capJson`plan approve ${root.id} --expect-version 0`;
    await until('a and b to start', async () => {
      const [na, nb] = [await node(w, a), await node(w, b)];
      return na.currentRunId !== null && nb.currentRunId !== null;
    });
    expect((await node(w, c)).currentRunId).toBeNull();

    // c waits for both.
    await markDone(w, a);
    await new Promise((r) => setTimeout(r, 1000));
    expect((await node(w, c)).currentRunId).toBeNull();
    await markDone(w, b);
    await until('c to start', async () => (await node(w, c)).currentRunId !== null);
    await markDone(w, c);

    // A restart finds every leaf already run: recovery resumes sessions, but no fresh run starts.
    // Workers only: the tree's leader (#101) is a run too.
    const fresh = async () =>
      (
        await w.capJson<{ items: { role: string; resumedFrom: string | null }[] }>`run list`
      ).items.filter((r) => r.role === 'worker' && r.resumedFrom === null).length;
    expect(await fresh()).toBe(3);
    await w.daemon.kill9();
    await w.daemon.start();
    await new Promise((r) => setTimeout(r, 1500));
    expect(await fresh()).toBe(3);

    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });
});
