// #103 acceptance at the black-box layer: Needs you reviewed tree by tree. Two failed checks in
// one tree and one in another come back from ask.trees grouped and in tree order, with the
// verdict on each node.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, AskTree, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until<T>(fn: () => Promise<T | undefined>, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const newTask = async (w: World, title: string, parent?: string): Promise<Task> =>
  parent === undefined
    ? (await w.capJson<{ task: Task }>`task new ${title}`).task
    : (await w.capJson<{ task: Task }>`task new ${title} --parent ${parent}`).task;

const failAsks = async (w: World, taskId: string): Promise<Ask[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId} --state open`).items.filter(
    (a) => a.kind === 'verify_fail',
  );

describe.skipIf(!realDaemonAvailable())(
  'review Needs you tree by tree',
  { timeout: 120_000 },
  () => {
    test('ask.trees groups failed checks per tree; the TUI steps through them and t re-verifies', async () => {
      const w = await world({});
      writeFileSync(
        join(w.home, 'config.json'),
        JSON.stringify({ verify: { commands: ['echo lint broke >&2; exit 3'] } }),
      );
      const login = await newTask(w, '修登录重试');
      const repro = await newTask(w, '复现 bug', login.id);
      const retry = await newTask(w, '改重试逻辑', login.id);
      const wiki = await newTask(w, 'Wiki import');
      // Raised out of tree order: the review order must come from the tree.
      for (const t of [wiki, retry, repro]) {
        await w.cap`task verify ${t.id}`;
        await until(async () => ((await failAsks(w, t.id)).length > 0 ? true : undefined));
      }

      const got = await w.capJson<{ trees: AskTree[]; loose: Ask[] }>`ask trees`;
      expect(got.trees.map((t) => [t.title, t.asks.map((a) => a.taskId)])).toEqual([
        ['修登录重试', [repro.id, retry.id]],
        ['Wiki import', [wiki.id]],
      ]);
      expect(got.trees.flatMap((t) => t.asks.map((a) => a.kind))).toEqual([
        'verify_fail',
        'verify_fail',
        'verify_fail',
      ]);
      expect(got.loose).toEqual([]);
      // The verdict rides on the node for every client.
      const node = (await w.capJson<{ task: TaskNode }>`task get ${repro.id}`).task;
      expect(node.verdict).toMatchObject({
        stage: 'commands',
        result: 'fail',
      });

      // Walking the review in `capi tui` (], }, t, x) is tui-v2/review-trees.test.ts.
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
