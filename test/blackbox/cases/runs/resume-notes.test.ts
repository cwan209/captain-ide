// Luke's install 12/21 (#677): a "重启后接着跑了" card (the step in progress may not have finished)
// was filed at every restart, with nothing to do on it. The agent is told instead (12/23).
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const openAsks = async (w: World): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a run resumed mid-step',
  { timeout: 120_000 },
  () => {
    test('no card, also not after two restarts, and the run carries on', async () => {
      const w = await world({ agents: { worker: 'busy-long' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the worker busy', async () => {
        const { text } = await w.capJson<{ text: string }>`run screen ${run.id}`;
        return text.includes('Working on it');
      });

      await w.daemon.stop();
      await w.daemon.start();
      await w.daemon.stop();
      await w.daemon.start();
      expect(await openAsks(w)).toEqual([]);

      const last = (await runs(w)).find(
        (r) => r.resumedFrom !== null && !['interrupted', 'exited', 'killed'].includes(r.state),
      );
      expect(last).toBeDefined();
      await w.capJson`wait --any ${last?.id ?? ''}:idle --timeout 60s`;
      expect((await openAsks(w)).filter((a) => a.kind === 'interrupted')).toEqual([]);
    });

    test('what the interrupted run was blocked on closes with it (#678)', async () => {
      const w = await world({ agents: { worker: 'blocked-quiet' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Waits on me'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until('the blocked card', async () =>
        (await openAsks(w)).some((a) => a.runId === run.id && a.body.includes('terminal')),
      );

      await w.daemon.stop();
      await w.daemon.start();
      expect(
        (await openAsks(w)).filter((a) => a.runId === run.id && a.kind !== 'interrupted'),
      ).toEqual([]);
    });
  },
);
