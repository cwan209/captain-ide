// M3 end to end: Captain drafts a three-level tree, the person approves it, the scheduler and the
// leader run it, each subtask is verified and merged into its parent's branch, the finished root is
// verified, and Captain pushes the integration branch and opens one draft PR holding every subtask's
// work. Each step has its own case elsewhere; this one checks they hand over to each other.
import { execFileSync } from 'node:child_process';
import type { Ask, CodeDiff, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 120_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

type Node = Task & { depth: number };
const nodes = async (w: World) => (await w.capJson<{ nodes: Node[] }>`task tree --depth 5`).nodes;
const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

describe.skipIf(!realDaemonAvailable())('M3 journey', { timeout: 240_000 }, () => {
  test('plan → approve → leader and workers → merges → root verified → draft PR', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: {
        captain: 'captain-plans',
        leader: 'idle',
        worker: 'commit-task',
        verifier: 'verify-pass',
      },
      env: {
        CAPTAIN_SCHEDULER: '1',
        CAPTAIN_SCHEDULER_SETTLE_MS: '200',
        CAPTAIN_AUTO_VERIFY: '1',
        CAPTAIN_AUTO_PR: '1',
      },
    });
    await w.capJson`captain send ${'make a test tree'}`;
    await until('the draft tree', async () => (await nodes(w)).length === 5, 60_000);
    const drafted = await nodes(w);
    expect(drafted.every((n) => n.phase === 'draft')).toBe(true);
    const root = drafted.find((n) => n.parentId === null);
    if (!root) throw new Error('no root');

    const { task } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    await w.capJson`plan approve ${task.id} --expect-version ${task.version}`;

    await until(
      'the root to be done',
      async () => (await w.capJson<{ task: Task }>`task get ${root.id}`).task.intent === 'done',
    ).catch(async (e: unknown) => {
      const dump = (await nodes(w)).map((n) => `${n.title} ${n.phase} ${n.intent}`);
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map(
        (a) => `${a.kind}: ${a.body.slice(0, 200)}`,
      );
      const rs = (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.map(
        (r) => `${r.role} ${r.taskId} ${r.state}`,
      );
      throw new Error(`${String(e)}\n${dump.join('\n')}\n${asks.join('\n')}\n${rs.join('\n')}`);
    });
    const done = await nodes(w);
    expect(done.every((n) => n.intent === 'done')).toBe(true);
    const runs = (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
    expect(runs.filter((r) => r.role === 'leader' && r.taskId === root.id)).toHaveLength(1);

    // One draft PR for the whole tree, from the root's integration branch.
    const branch = branchOf(root);
    await until('the PR to be noted', async () =>
      (await notes(w, root.id)).some((t) => t.includes('opened by Captain, draft')),
    );
    const creates = (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');
    expect(creates).toHaveLength(1);
    expect(creates[0]).toEqual(expect.arrayContaining(['--draft', '--head', branch]));

    // The pushed branch carries every leaf's commit, merged up through Part A.
    execFileSync('git', ['fetch', '-q', w.remote, branch], { cwd: w.repo });
    const files = execFileSync('git', ['ls-tree', '--name-only', 'FETCH_HEAD'], {
      cwd: w.repo,
      encoding: 'utf8',
    });
    for (const title of ['A1', 'A2', 'Part B']) {
      const leaf = done.find((n) => n.title === title);
      expect(files).toContain(`${leaf?.id ?? title}.txt`);
    }

    // A middle node merged into the root still shows its own files (#184): its merge commit.
    const partA = done.find((n) => n.title === 'Part A');
    if (!partA) throw new Error('no Part A');
    const mid = await w.capJson<CodeDiff>`code diff ${partA.id}`;
    const midFiles = mid.files.map((f) => f.path);
    for (const title of ['A1', 'A2']) {
      const leaf = done.find((n) => n.title === title);
      expect(midFiles).toContain(`${leaf?.id ?? title}.txt`);
    }
    expect(midFiles).not.toContain(`${done.find((n) => n.title === 'Part B')?.id ?? ''}.txt`);

    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
