// Exploratory testing 12/24 (LD71): Captain's folder was moved while agents worked. The cards said
// what to do and to restart then; the restart did nothing about them, and the work stood still.
import { renameSync, rmSync } from 'node:fs';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const cards = async (w: World): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
    (a) => a.kind === 'interrupted',
  );

/** One card, which says why; it comes once the daemon has tried. */
async function card(w: World): Promise<Ask> {
  await expect.poll(async () => (await cards(w)).length, { timeout: 20_000 }).toBe(1);
  const [only] = await cards(w);
  if (only === undefined) throw new Error('no card');
  return only;
}

async function restart(w: World): Promise<void> {
  await w.daemon.stop();
  await w.daemon.start();
}

describe.skipIf(!realDaemonAvailable())('an agent that a start did not bring up', () => {
  test('is tried again at every start until it works', { timeout: 120_000 }, async () => {
    const w = await world({ agents: { worker: 'silent-work' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;
    await w.daemon.stop();
    renameSync(run.cwd, `${run.cwd}-away`);
    await w.daemon.start();
    const first = await card(w);
    expect(first.body).toContain(`${run.cwd} does not exist`);

    // Not settled yet: one card again, not a second one.
    await restart(w);
    await expect.poll(async () => (await card(w)).id, { timeout: 20_000 }).not.toBe(first.id);

    await w.daemon.stop();
    renameSync(`${run.cwd}-away`, run.cwd);
    await w.daemon.start();
    await expect
      .poll(async () => (await runs(w)).filter((r) => r.state === 'working').length, {
        timeout: 30_000,
      })
      .toBe(1);
    const working = (await runs(w)).find((r) => r.state === 'working');
    expect(working).toMatchObject({ sessionRef: run.sessionRef, taskId: task.id, cwd: run.cwd });
    expect(await cards(w)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('stays down once the person closed its card', { timeout: 120_000 }, async () => {
    const w = await world({ agents: { worker: 'silent-work' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Not needed'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;
    await w.daemon.stop();
    renameSync(run.cwd, `${run.cwd}-away`);
    await w.daemon.start();
    await w.capJson`ask dismiss ${(await card(w)).id}`;
    const before = (await runs(w)).length;
    await w.daemon.stop();
    renameSync(`${run.cwd}-away`, run.cwd);
    await w.daemon.start();
    // Its start would come within moments of the daemon's.
    await new Promise((r) => setTimeout(r, 2_000));
    expect(await runs(w)).toHaveLength(before);
    expect(await cards(w)).toEqual([]);
  });

  test('goes on with what the person writes on its card', { timeout: 120_000 }, async () => {
    const w = await world({ agents: { worker: 'silent-work' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Folder gone'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;
    await w.daemon.stop();
    rmSync(run.cwd, { recursive: true });
    await w.daemon.start();
    await w.capJson`ask answer ${(await card(w)).id} --text ${'Go on without the folder'}`;
    await expect
      .poll(async () => (await runs(w)).filter((r) => r.state === 'working').length, {
        timeout: 30_000,
      })
      .toBe(1);
    const working = (await runs(w)).find((r) => r.state === 'working');
    expect(working).toMatchObject({ taskId: task.id, cwd: run.cwd });
    await expect
      .poll(() => JSON.stringify(w.agentLog().filter((e) => e.t === 'input')), { timeout: 20_000 })
      .toContain('Go on without the folder');
    expect(await cards(w)).toEqual([]);
  });
});
