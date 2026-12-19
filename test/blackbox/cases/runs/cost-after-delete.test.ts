// #255 (v2 dogfood A-7): a hard delete removed the deleted runs' spend from `run cost` and from the
// tree's totals. Money spent stays spent: the parent keeps counting it, and so do the totals once
// the whole tree is gone.
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

interface CostSum {
  usd: number;
  isEstimate: boolean;
  sessions: number;
}
interface Costs {
  tasks: CostSum;
  byRole: Record<'captain' | 'leader' | 'worker' | 'verifier', CostSum>;
}

// Fixed in the Rust daemon only: the TS packages are frozen (CLAUDE.md).
describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'cost after a hard delete',
  { timeout: 90_000 },
  () => {
    test('deleting a subtask keeps its spend on the parent and in the totals', async () => {
      const w = await world({ agents: { worker: 'spend' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache layer'}`;
      const kids: Task[] = [];
      for (const title of ['Pick a store', 'Wire it in']) {
        kids.push(
          (await w.capJson<{ task: Task }>`task new ${title} --parent ${root.id} --phase approved`)
            .task,
        );
      }
      for (const k of kids) {
        const { run } = await w.capJson<{ run: Run }>`run start ${k.id}`;
        await until('the run to report its cost', async () => {
          const r = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
          return r.costUsd === 0.25;
        });
        await w.capJson`run stop ${run.id} --yes`;
      }
      const badges = async (id: string) =>
        (await w.capJson<{ task: TaskNode }>`task get ${id}`).task.badges;
      expect(await badges(root.id)).toMatchObject({ costUsd: 0.5 });

      await w.cap`task delete ${kids[0]?.id ?? ''} --force --yes --json`;
      expect(await badges(root.id)).toMatchObject({ costUsd: 0.5 });
      expect((await w.capJson<Costs>`run cost ${root.id}`).tasks).toMatchObject({
        usd: 0.5,
        sessions: 2,
      });
      const all = await w.capJson<Costs>`run cost`;
      expect(all.tasks).toMatchObject({ usd: 0.5, sessions: 2 });
      expect(all.byRole.worker.usd).toBe(0.5);

      // The whole tree gone: nothing left to hang it on, the totals still count it.
      await w.cap`task delete ${root.id} --force --yes --json`;
      const after = await w.capJson<Costs>`run cost`;
      expect(after.tasks).toMatchObject({ usd: 0.5, sessions: 2 });
      expect(after.byRole.worker.usd).toBe(0.5);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
