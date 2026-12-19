// #130: cost per task and per tree. Run costs roll up to the parent (leaders and verifiers too),
// Captain's own spend stays apart, and a resumed session is not counted twice (§8.3).
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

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
  captain: CostSum | null;
  byRole: Record<'captain' | 'leader' | 'worker' | 'verifier', CostSum>;
}

const badges = async (w: World, id: string) =>
  (await w.capJson<{ task: TaskNode }>`task get ${id}`).task.badges;
const runCost = async (w: World, id: string) =>
  (await w.capJson<{ run: Run }>`run get ${id}`).run.costUsd;

describe.skipIf(!realDaemonAvailable())('cost per task and tree', { timeout: 90_000 }, () => {
  test("two children's runs add up on the parent; Captain's spend stays apart", async () => {
    // Pinned to the headless dock: its Captain cost is exact, from stream-json. A terminal Captain's
    // is an estimate from its statusLine and has no case yet (test/blackbox/V2-REVIEW.md).
    const w = await world({
      agents: { captain: 'captain', worker: 'spend' },
      env: { CAPTAIN_CAPTAIN_TERMINAL: '0' },
    });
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
      await until('the run to report its cost', async () => (await runCost(w, run.id)) === 0.25);
    }
    await w.capJson`captain send ${'hello'}`;
    await until('Captain to report its cost', async () => {
      const c = await w.capJson<Costs>`run cost`;
      return (c.captain?.usd ?? 0) > 0;
    });

    expect(await badges(w, root.id)).toMatchObject({
      costUsd: 0.5,
      ownCostUsd: 0,
      costIsEstimate: true,
    });
    expect(await badges(w, kids[0]?.id ?? '')).toMatchObject({ costUsd: 0.25, ownCostUsd: 0.25 });
    // The home list carries the same rollup.
    const home = await w.capJson<{ nodes: TaskNode[] }>`task tree`;
    expect(home.nodes.find((n) => n.id === root.id)?.badges.costUsd).toBe(0.5);

    const all = await w.capJson<Costs>`run cost`;
    expect(all.tasks).toEqual({ usd: 0.5, isEstimate: true, sessions: 2 });
    // Headless Captain: exact, from its stream-json result; never part of a task's cost.
    expect(all.captain).toMatchObject({ isEstimate: false, sessions: 1 });
    // Headless Captain has no statusLine: its context use comes from the stream (#182).
    const captainRun = (await w.capJson<{ items: Run[] }>`run list --limit 20`).items.find(
      (r) => r.role === 'captain',
    );
    expect(captainRun).toMatchObject({ ctxTokens: 20000, ctxWindow: 200000, ctxPct: 10 });
    expect(all.byRole.worker.usd).toBe(0.5);
    expect(all.byRole.captain.usd).toBe(all.captain?.usd);
    const tree = await w.capJson<Costs>`run cost ${root.id}`;
    expect(tree.tasks.usd).toBe(0.5);
    expect(tree.captain).toBeNull();
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a run resumed after a daemon crash is not counted twice', async () => {
    const w = await world({ agents: { worker: 'spend' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Keep going'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the first spend', async () => (await runCost(w, run.id)) === 0.25);
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

    await w.daemon.kill9();
    await w.daemon.start();
    let next = '';
    await until('the resumed run to report the session total', async () => {
      const all = (await w.capJson<{ items: Run[] }>`run list --limit 20`).items;
      const r = all.find((x) => x.resumedFrom === run.id);
      next = r?.id ?? '';
      return r?.costUsd === 0.25;
    });
    expect(next).not.toBe('');
    // The session reported 0.25 then 0.5: each run shows what it spent (#182), so the run list
    // adds up to the session's cost instead of 0.75.
    const runs = (await w.capJson<{ items: Run[] }>`run list --limit 20`).items;
    expect(runs.reduce((sum, r) => sum + (r.costUsd ?? 0), 0)).toBe(0.5);
    expect((await badges(w, task.id)).costUsd).toBe(0.5);
    expect((await w.capJson<Costs>`run cost ${task.id}`).tasks).toEqual({
      usd: 0.5,
      isEstimate: true,
      sessions: 1,
    });
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // The v2 TUI (Rust capi) is covered by tui-v2/task-page.test.ts.
  test.skipIf(CLI_IMPL === 'rust')(
    'capi tui: the main list and the task page show the tree cost, Captain its own',
    async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'spend' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cost tree'}`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'Spender'} --parent ${root.id} --phase approved`;
      const { run } = await w.capJson<{ run: Run }>`run start ${kid.id}`;
      await until('the run to report its cost', async () => (await runCost(w, run.id)) === 0.25);
      await w.capJson`captain send ${'hello'}`;
      await until('Captain to report its cost', async () => {
        const c = await w.capJson<Costs>`run cost`;
        return (c.captain?.usd ?? 0) > 0;
      });
      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      const home = await tui.waitFor('~$0.25');
      expect(home).toMatch(/Cost tree.*0\/1.*~\$0\.25/);
      // Captain's spend (fake headless turn: $0.002) is in the chat title, not in the tree's.
      expect(home).toMatch(/captain .*\$0\.002/);
      tui.write('\x02' + '1');
      const page = await tui.waitFor('home › ');
      expect(page).toMatch(/home › .*Cost tree.*0\/1 · ~\$0\.25/);
      tui.write('\x02' + 'd');
      expect(await tui.exited).toBe(0);
    },
  );
});
