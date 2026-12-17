// #108: Captain offers several first-level splits of complex work; the person picks one with
// `capi plan pick`, the rest are archived (still readable), and the picked plan approves and runs.
import type { Event, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Node {
  id: string;
  parentId: string | null;
  title: string;
  phase: string;
  isOption: boolean;
  archivedAt: string | null;
  version: number;
}

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const tree = async (w: World, archived = false): Promise<Node[]> =>
  (archived
    ? await w.capJson<{ nodes: Node[] }>`task tree --depth 5 --include-archived`
    : await w.capJson<{ nodes: Node[] }>`task tree --depth 5`
  ).nodes;

describe.skipIf(!realDaemonAvailable())('plan options', { timeout: 150_000 }, () => {
  test('Captain offers three splits; the person picks one, the rest stay readable', async () => {
    const w = await world({
      agents: { captain: 'captain-options', worker: 'idle', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '200' },
    });
    await w.capJson`captain send ${'rework export'}`;
    // About 25 capi calls from the fake Captain: slow on a loaded CI box.
    await until(
      'three options of three subtasks',
      async () => (await tree(w)).length === 13,
      60_000,
    );

    const offered = await tree(w);
    const root = offered.find((n) => n.parentId === null);
    const options = offered.filter((n) => n.isOption);
    expect(options.map((o) => o.title)).toEqual([
      'Option A by format',
      'Option B by layer',
      'Option C spike first',
    ]);
    expect(options.every((o) => o.parentId === root?.id && o.phase === 'draft')).toBe(true);

    // Nothing runs, and the plan cannot be approved, while the choice is open.
    const { task: r0 } = await w.capJson<{ task: Task }>`task get ${root?.id ?? ''}`;
    const refused = await w.cap`plan approve ${r0.id} --expect-version ${r0.version} --json`;
    expect(refused.code).toBe(7);
    expect(refused.envelope).toMatchObject({
      ok: false,
      error: { data: { problems: [{ taskId: r0.id, problem: 'unpicked_options' }] } },
    });

    const b = options[1];
    if (!b) throw new Error('no option B');
    const picked = await w.capJson<{
      parentId: string;
      kept: string[];
      dropped: string[];
    }>`plan pick ${b.id} --expect-version ${b.version}`;
    expect(picked.parentId).toBe(r0.id);
    expect(picked.dropped).toEqual([options[0]?.id, options[2]?.id]);

    const after = await tree(w);
    expect(after.map((n) => n.title)).toEqual(['Export rework', 'B1', 'B2', 'B3']);
    expect(after.slice(1).every((n) => n.parentId === r0.id)).toBe(true);
    // The options not picked are archived, not gone: the history still shows them.
    const all = await tree(w, true);
    const archived = all.filter((n) => n.archivedAt !== null).map((n) => n.title);
    expect(archived).toEqual(
      expect.arrayContaining(['Option A by format', 'A1', 'Option C spike first', 'C3']),
    );
    const { events } = await w.capJson<{
      events: Event[];
    }>`events tail --entity task --entity-id ${r0.id}`;
    expect(events.find((e) => e.type === 'plan.picked')?.payload).toMatchObject({
      picked: b.id,
      kept: picked.kept,
      dropped: picked.dropped,
    });

    // The picked split approves and runs: B1 first, since B2 waits on it.
    const { task: r1 } = await w.capJson<{ task: Task }>`task get ${r0.id}`;
    await w.capJson`plan approve ${r1.id} --expect-version ${r1.version}`;
    await until('a worker on B1', async () => {
      const runs = (await w.capJson<{ items: Run[] }>`run list`).items;
      return runs.some((r) => r.role === 'worker' && r.taskId === picked.kept[0]);
    });
    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });

  test('an option goes only under a draft plan', async () => {
    const w = await world();
    const { task: card } = await w.capJson<{ task: Task }>`task new ${'Card'}`;
    const r = await w.cap`task new ${'Option X'} --parent ${card.id} --option --json`;
    expect(r.code).toBe(7);
    expect(r.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
  });
});
