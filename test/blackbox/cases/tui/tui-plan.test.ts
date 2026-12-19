// Approving a draft tree from `capi tui`: the plan review is in Needs you, `]` opens the tree with the
// review card, `n` sends it back to Captain with a note, `y` approves it. A plan with split options
// (#108) is picked with `p` twice on the option.
import type { Ask, CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  asCaptain,
  CLI_IMPL,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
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

const openReview = (w: World, taskId: string) =>
  until(async () =>
    (await w.capJson<{ items: Ask[] }>`ask list --task-id ${taskId} --state open`).items.find(
      (a) => a.kind === 'plan_review',
    ),
  );

const CTRL_B = '\x02';

// Covered for the Rust capi by tui-v2/panel-plan-review.test.ts; this still guards the frozen TS TUI.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: plan review',
  { timeout: 120_000 },
  () => {
    test('Needs you → draft tree → n sends it back with a note → y approves the revised plan', async () => {
      const w = await world({ agents: { captain: 'captain-exec' } });
      // Captain drafts and submits it (only Captain's plans can be sent back).
      await asCaptain(
        w,
        'J="node $FAKE_AGENT_DIR/jget.ts"; R=$(capi task new "登录改版" --json | $J data.task.id) && capi task new "后端接口" --parent "$R" --brief "加 /login" --acceptance "测试通过" --json && capi task new "登录页面" --parent "$R" --brief "做表单" --json && capi plan submit "$R" --json',
      );
      const built = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes;
      const [root, api, page] = ['登录改版', '后端接口', '登录页面'].map((t) => {
        const n = built.find((x) => x.title === t);
        if (n === undefined) throw new Error(`Captain built no ${t}`);
        return n;
      });
      if (root === undefined || api === undefined || page === undefined) throw new Error('no tree');
      const first = await openReview(w, root.id);

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('🙋 等你 (1)');
      tui.write(']');
      const card = await tui.waitFor('y 批准');
      expect(card).toContain('📝 计划草稿 · 2 个子任务');
      // Approve would refuse this plan: the card says why before anyone presses y.
      expect(card).toContain('1 个缺 brief 或完成条件：登录页面');
      // The draft children are drawn in the tree.
      expect(card).toContain('后端接口');
      expect(card).toContain('登录页面');

      // y now is refused, in the TUI's words, and nothing changes.
      tui.write('y');
      await tui.waitFor('批准被拒：「登录页面」缺完成条件');
      expect((await w.capJson<{ task: Task }>`task get ${root.id}`).task.phase).toBe('draft');

      tui.write('n');
      await tui.waitFor('写打回的理由');
      tui.write('页面要先有设计稿');
      tui.write('\r');
      await tui.waitFor('已打回');
      const sent = await until(async () => {
        const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
        return items.find((m) => m.body.includes('页面要先有设计稿'));
      });
      expect(sent.body).toContain('[plan sent back]');
      await tui.waitFor('🙋 0 等你');

      // Captain revises and submits again: a fresh review, and y approves the whole tree.
      await w.capJson`task set ${page.id} --acceptance ${'按设计稿还原'} --expect-version ${page.version}`;
      await w.capJson`plan submit ${root.id} --note ${'页面按设计稿做了'}`;
      const second = await openReview(w, root.id);
      expect(second.id).not.toBe(first.id);
      await tui.waitFor('树在上面');
      // Submitted by hand here, so the card says it was the person, not Captain.
      await tui.waitFor('你：页面按设计稿做了');
      tui.write('y');
      await tui.waitFor('已批准');
      const approved = await until(async () => {
        const { task } = await w.capJson<{ task: Task }>`task get ${api.id}`;
        return task.phase === 'approved' ? task : undefined;
      });
      expect(approved.phase).toBe('approved');
      await tui.waitFor('🙋 0 等你');

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
    test("the person's own draft: the card approves or comments, n does not send it to Captain", async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'自己拆的'} --phase draft`;
      await w.capJson`task new ${'第一步'} --parent ${root.id} --brief ${'做'} --acceptance ${'好了'}`;
      await w.capJson`plan submit ${root.id}`;
      await openReview(w, root.id);

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('🙋 等你 (1)');
      tui.write(']');
      const card = await tui.waitFor('y 批准  2 去 plan 页评论');
      expect(card).not.toContain('打回给 captain');
      tui.write('n');
      await tui.waitFor('这是你自己拆的计划');
      const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
      expect(items.some((m) => m.body.includes('[plan sent back]'))).toBe(false);
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('a plan with split options: p twice on one keeps it, the others are archived', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'导出改版'} --phase draft`;
      for (const [option, child] of [
        ['方案甲 按格式', '甲一'],
        ['方案乙 按层', '乙一'],
      ] as const) {
        const { task: o } = await w.capJson<{
          task: Task;
        }>`task new ${option} --parent ${root.id} --option --brief ${'取舍'}`;
        await w.capJson`task new ${child} --parent ${o.id} --brief ${'做'} --acceptance ${'好了'}`;
      }
      await w.capJson`plan submit ${root.id}`;
      await openReview(w, root.id);

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('🙋 等你 (1)');
      tui.write(']');
      await tui.waitFor('y 批准');
      // Walk the tree until p arms 方案乙; p on any other node only flashes a hint.
      for (let i = 0; i < 8; i++) {
        tui.write('p');
        const armed = await tui
          .waitFor((s) => s.includes('再按一次 p，选「方案乙'), 1_000)
          .then(() => true)
          .catch(() => false);
        if (armed) break;
        tui.write('j');
      }
      await tui.waitFor('再按一次 p，选「方案乙');
      tui.write('p');
      await tui.waitFor('已选「方案乙');
      const kept = await until(async () => {
        const { nodes } = await w.capJson<{
          nodes: (Task & { depth: number })[];
        }>`task tree --depth 5`;
        return nodes.some((n) => n.title === '乙一' && n.parentId === root.id) ? nodes : undefined;
      });
      expect(kept.map((n) => n.title)).toEqual(['导出改版', '乙一']);

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
