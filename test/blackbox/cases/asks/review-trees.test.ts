// #103 acceptance at the black-box layer: Needs you reviewed tree by tree. Two failed checks in
// one tree and one in another come back from ask.trees grouped and in tree order; in `capi tui`
// `]` walks the first tree before the second, `}` jumps trees, and `t` verifies a node again,
// which closes its old verify_fail ask (a fresh one comes back while the check still fails).
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, AskTree, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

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

const CTRL_B = '\x02';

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

      // The Rust capi's v2 TUI walks the same review in tui-v2/review-trees.test.ts.
      if (CLI_IMPL === 'rust') return;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('▾ 修登录重试 · 2');
      await tui.waitFor('▾ Wiki import · 1');
      tui.write(']');
      const page = await tui.waitFor('needs you · 这棵树 1/2 · 树 1/2');
      expect(page).toContain('verdict FAIL 检查');
      expect(page).toContain('t 重验');
      tui.write(']');
      await tui.waitFor('needs you · 这棵树 2/2 · 树 1/2');
      tui.write('}');
      await tui.waitFor('needs you · 这棵树 1/1 · 树 2/2');
      tui.write('{');
      await tui.waitFor('needs you · 这棵树 1/2 · 树 1/2');

      // t on 复现 bug: its old ask is closed, the check runs again and fails again.
      const before = (await failAsks(w, repro.id)).map((a) => a.id);
      tui.write('t');
      await tui.waitFor('已开始重验「复现 bug」');
      const after = await until(async () => {
        const open = await failAsks(w, repro.id);
        return open.length === 1 && open[0]?.id !== before[0] ? open : undefined;
      });
      expect(after).toHaveLength(1);
      const old = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${repro.id}`).items.find(
        (a) => a.id === before[0],
      );
      expect(old).toMatchObject({
        state: 'dismissed',
        closedBy: 'system',
        closeReason: 'verified again',
      });
      const verdicts = await w.capJson<{ items: { result: string }[] }>`verdict list ${repro.id}`;
      expect(verdicts.items.map((v) => v.result)).toEqual(['fail', 'fail']);

      // x on the next ask in the tree: closed by the person, with no reason.
      tui.write(']');
      await tui.waitFor('改重试逻辑');
      tui.write('x');
      await tui.waitFor('已不处理');
      const dismissed = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${retry.id}`).items;
        return items.find((a) => a.state === 'dismissed');
      });
      expect(dismissed).toMatchObject({ closedBy: 'user', closeReason: null });

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
