// Exploratory testing 12/22 (X3, X4): after three crashes Captain started in safe mode, and the
// restart its card asked for did not resume the interrupted run: the task showed failed and starting
// it again lost the session. Its permission card stayed too, and could be neither allowed nor denied.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const openAsks = async (w: World): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
const phase = async (w: World): Promise<string> =>
  (await w.capJson<{ phase: string }>`status`).phase;

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** Kills the daemon until it starts in safe mode; `ready` is awaited before each kill. */
async function crashIntoSafeMode(w: World, ready: () => Promise<void>): Promise<void> {
  for (let i = 0; i < 3; i++) {
    await ready();
    await w.daemon.kill9();
    await w.daemon.start();
  }
  expect(await phase(w)).toBe('safe_mode');
}

/** The run at the end of the chain of resumes. */
const last = async (w: World): Promise<Run> => {
  const all = await runs(w);
  const end = all.find((r) => !all.some((n) => n.resumedFrom === r.id));
  if (end === undefined) throw new Error('no run');
  return end;
};

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'leaving safe mode',
  { timeout: 120_000 },
  () => {
    test.each(['stop', 'kill9'] as const)(
      'the interrupted run carries on with its session (safe mode ended by %s)',
      async (how) => {
        const w = await world({ agents: { worker: 'silent-work' } });
        const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await crashIntoSafeMode(w, async () => {
          await w.capJson`wait --any ${(await last(w)).id}:working --timeout 30s`;
        });
        const left = await last(w);
        expect(left).toMatchObject({ state: 'interrupted', sessionRef: run.sessionRef });
        const cards = (await openAsks(w)).filter((a) => a.body.includes('safe mode'));
        expect(cards).toMatchObject([{ kind: 'interrupted', runId: left.id }]);

        if (how === 'kill9') {
          // Still in safe mode after one more crash: what waits is not forgotten.
          await w.daemon.kill9();
          await w.daemon.start();
          expect(await phase(w)).toBe('safe_mode');
          expect(await last(w)).toMatchObject({ id: left.id });
        }
        await w.daemon.stop();
        await w.daemon.start();
        expect(await phase(w)).toBe('ready');

        const next = await last(w);
        expect(next).toMatchObject({
          resumedFrom: left.id,
          sessionRef: run.sessionRef,
          taskId: task.id,
          cwd: run.cwd,
        });
        await w.capJson`wait --any ${next.id}:working --timeout 30s`;
        expect((await openAsks(w)).filter((a) => a.body.includes('safe mode'))).toEqual([]);

        // Once only: the next restart resumes the new run, not the old one again.
        await w.daemon.stop();
        await w.daemon.start();
        expect((await runs(w)).filter((r) => r.resumedFrom === left.id)).toHaveLength(1);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );

    test('a task closed meanwhile stays closed', async () => {
      const w = await world({ agents: { worker: 'silent-work' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Not needed'}`;
      await w.capJson`run start ${task.id}`;
      await crashIntoSafeMode(w, async () => {
        await w.capJson`wait --any ${(await last(w)).id}:working --timeout 30s`;
      });
      const left = await last(w);
      const { task: now } = await w.capJson<{ task: Task }>`task get ${task.id}`;
      await w.capJson`task set ${task.id} --intent cancelled --expect-version ${now.version}`;
      await w.daemon.stop();
      await w.daemon.start();
      expect((await runs(w)).some((r) => r.resumedFrom === left.id)).toBe(false);
      expect((await openAsks(w)).filter((a) => a.body.includes('safe mode'))).toEqual([]);
    });

    test('a permission card goes away with the run that asked', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Needs a yes'}`;
      await w.capJson`run start ${task.id}`;
      const permissions = async () => (await openAsks(w)).filter((a) => a.kind === 'permission');
      await crashIntoSafeMode(w, () =>
        until('the permission card', async () => (await permissions()).length === 1),
      );
      expect(await permissions()).toEqual([]);

      // The run that carries on asks for itself, and that card can be answered.
      await w.daemon.stop();
      await w.daemon.start();
      await until('the new card', async () => (await permissions()).length === 1);
      const card = (await permissions())[0];
      expect(card?.runId).toBe((await last(w)).id);
      await w.capJson`ask decide ${card?.id ?? ''} --decision allow`;
    });
  },
);
