// The task page's emoji buttons (Luke 12/19: too much was key-only). A click sends the key the
// button names, so the same guards hold: approve and allow still take two clicks in a row.
// `capi panel task <root>` in a real pty against a real daemon; only the Rust capi has it.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const SIZE = { cols: 160, rows: 40 };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await sleep(200);
  }
}

/** A left click (SGR 1006) on the first cell of `text`, which must be on screen. */
async function press(p: PtyCapi, text: string): Promise<void> {
  await p.waitFor(text);
  const { x, y } = p.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  p.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page buttons',
  { timeout: 120_000 },
  () => {
    test('menu, add a child and a prompt answered by clicks; tabs are buttons too', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'按钮任务'}`;
      const p = ptyCapi(w, ['panel', 'task', root.id], SIZE);
      await p.waitFor('🌳1 任务');

      // The menu's items are buttons too; its prompt is answered with the bar's ✅.
      await press(p, '[🧰 操作 m]');
      await press(p, '🌱 加子任务…');
      await p.waitFor('下加子任务');
      p.write('点出来的子任务');
      await press(p, '[✅ 确定 ⏎]');
      await p.waitFor('点出来的子任务');

      // ❌ drops a prompt like Esc.
      await press(p, '[🌱 子任务 +]');
      await p.waitFor('下加子任务');
      p.write('不要了');
      await press(p, '[❌ 取消 Esc]');
      await p.waitFor((s) => !s.includes('下加子任务'));
      const kids = await w.capJson<{ nodes: Task[] }>`task tree --depth 2`;
      expect(kids.nodes.map((n) => n.title)).toContain('点出来的子任务');
      expect(kids.nodes.map((n) => n.title)).not.toContain('不要了');

      // A tab label is clickable and its bar changes with it.
      await press(p, '📊4 报告');
      await p.waitFor('[🔄 刷新 u]');
      p.kill();
    });

    test('approve a draft: the first click on ✅ only arms, the second approves', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'草稿任务'} --phase draft`;
      await w.capJson`task new ${'一步'} --parent ${root.id} --brief ${'做'} --acceptance ${'好了'}`;
      const p = ptyCapi(w, ['panel', 'task', root.id], SIZE);
      // A draft's first button takes the person to the plan tab.
      await press(p, '[📝 去批准 2]');
      await p.waitFor('PLAN.md');
      await press(p, '[✅ 批准 y y]');
      await p.waitFor('再按一次 y');
      await sleep(1_000);
      expect((await getTask(w, root.id)).phase).toBe('draft');
      await press(p, '[✅ 批准 y y]');
      await p.waitFor('已批准');
      expect((await getTask(w, root.id)).phase).toBe('approved');
      p.kill();
    });

    test('Needs you: 👉 steps to the ask, ✅ allows on the second click, 🚫 denies with a reason', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'修登录'}`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'复现'} --parent ${root.id}`;
      await w.capJson<{ run: Run }>`run start ${child.id}`;
      const first = await until(
        async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items[0],
      );
      const p = ptyCapi(w, ['panel', 'task', root.id], SIZE);
      await press(p, '[👉 下一件 ]]');
      await p.waitFor('touch approved.txt');

      await press(p, '[✅ 允许 y y]');
      await p.waitFor('再按一次 y 允许');
      expect(
        (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items[0]?.state,
      ).toBe('open');
      await press(p, '[✅ 允许 y y]');
      await p.waitFor('允许：好了');
      const answered = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items;
        return items.find((a) => a.id === first.id && a.state === 'answered');
      });
      expect(answered.answer).toBe('allow');

      await p.waitFor('Write: /etc/hosts');
      await press(p, '[🚫 拒绝 n]');
      await p.waitFor('拒绝的理由');
      p.write('不行');
      await press(p, '[✅ 发送 ⏎]');
      await p.waitFor('拒绝：好了');
      const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`;
      expect(asks.items.map((a) => a.answer)).toContain('deny: 不行');
      p.kill();
    });
  },
);
