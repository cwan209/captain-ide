// #103 on the v2 panels (the TUI half of asks/review-trees.test.ts): Needs you reviewed tree by
// tree. `]` walks the first tree before the second, `}` / `{` jump trees (each tree in its own
// window), `t` verifies a node again, which closes its old verify_fail ask, and `x` dismisses.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

const servers: string[] = [];

afterEach(async () => {
  for (const sock of servers.splice(0)) {
    try {
      execFileSync('pkill', ['-f', '--', `--mux-server ${sock}`]);
    } catch {
      // already gone
    }
  }
  await closeAllWorlds();
});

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

const PREFIX = '\x02';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 review Needs you tree by tree',
  { timeout: 120_000 },
  () => {
    test('] walks a tree, } and { jump trees, t re-verifies, x dismisses', async () => {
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

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 40 });
      await tui.waitFor('🙋 等你 3');
      tui.write(']');
      // The card's hint line is drawn last: a screen read between its rows misses it.
      const page = await tui.waitFor(
        (s) => s.includes('needs you · 这棵树 1/2 · 树 1/2') && s.includes('t 重验'),
      );
      expect(page).toContain('verdict FAIL 检查');
      tui.write(']');
      await tui.waitFor('needs you · 这棵树 2/2 · 树 1/2');
      tui.write('}');
      await tui.waitFor('needs you · 这棵树 1/1 · 树 2/2');
      tui.write('{');
      await tui.waitFor('needs you · 这棵树 1/2 · 树 1/2');

      // t on 复现 bug: its old ask is closed, the check runs again and fails again.
      const before = (await failAsks(w, repro.id)).map((a) => a.id);
      tui.write('t');
      await tui.waitFor('再按一次 t 让 verifier 重验「复现 bug」');
      tui.write('t');
      await tui.waitFor('重验「复现 bug」：好了');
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

      // x on the next ask in the tree: closed by the person, with no reason.
      tui.write(']');
      await tui.waitFor((s) => s.includes('▸') && s.includes('改重试逻辑') && s.includes('2/2'));
      tui.write('x');
      await tui.waitFor('不处理：好了');
      const dismissed = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${retry.id}`).items;
        return items.find((a) => a.state === 'dismissed');
      });
      expect(dismissed).toMatchObject({ closedBy: 'user', closeReason: null });

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
