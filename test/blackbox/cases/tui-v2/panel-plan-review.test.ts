// The plan review card on the v2 task page (old case tui-plan): Captain's draft tree shows a card on
// its root saying what approve would refuse; `y` is refused in the TUI's words, `n` sends it back
// to Captain with a note, a resubmitted plan gets a fresh card and `y` approves it. The person's own
// draft is not sent back to Captain. A plan with split options is picked with `p` twice. Runs
// `capi panel task <root>` in a real pty against a real daemon (Needs you `]` is the sidebar's).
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

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'task page plan review card',
  { timeout: 120_000 },
  () => {
    test('card says what approve refuses, n sends it back with a note, y approves the revision', async () => {
      const w = await world({ agents: { captain: 'captain-exec' } });
      await asCaptain(
        w,
        'J="node $FAKE_AGENT_DIR/jget.ts"; R=$(capi task new "登录改版" --json | $J data.task.id) && capi task new "后端接口" --parent "$R" --brief "加 /login" --acceptance "测试通过" --json && capi task new "登录页面" --parent "$R" --brief "做表单" --json && capi plan prose "$R" --prose "先接口后页面。" --expect-version 0 --json && capi plan submit "$R" --json',
      );
      const built = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes;
      const [root, api, page] = ['登录改版', '后端接口', '登录页面'].map((t) => {
        const n = built.find((x) => x.title === t);
        if (n === undefined) throw new Error(`Captain built no ${t}`);
        return n;
      });
      if (root === undefined || api === undefined || page === undefined) throw new Error('no tree');
      const first = await openReview(w, root.id);

      const p = ptyCapi(w, ['panel', 'task', root.id], { cols: 150, rows: 44 });
      const card = await p.waitFor('y 批准  n 打回给 captain');
      expect(card).toContain('📝 计划草稿 · 2 个子任务');
      // Approve would refuse this plan: the card says why before anyone presses y.
      expect(card).toContain('1 个缺 brief 或完成条件：登录页面');

      // y now is refused, in the TUI's words, and nothing changes.
      p.write('y');
      await p.waitFor('批准被拒：「登录页面」缺完成条件');
      expect((await w.capJson<{ task: Task }>`task get ${root.id}`).task.phase).toBe('draft');

      p.write('\x1b');
      p.write('n');
      await p.waitFor('写打回的理由');
      p.write('页面要先有设计稿\r');
      await p.waitFor('已打回');
      const sent = await until(async () => {
        const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
        return items.find((m) => m.body.includes('页面要先有设计稿'));
      });
      expect(sent.body).toContain('[plan sent back]');
      await p.waitFor((s) => !s.includes('y 批准'));

      // Captain revises and submits again: a fresh card, and y approves the whole tree.
      await w.capJson`task set ${page.id} --acceptance ${'按设计稿还原'} --expect-version ${page.version}`;
      await w.capJson`plan submit ${root.id} --note ${'页面按设计稿做了'}`;
      const second = await openReview(w, root.id);
      expect(second.id).not.toBe(first.id);
      await p.waitFor('树在上面');
      // Submitted by hand here, so the card says it was the person, not Captain.
      await p.waitFor('你：页面按设计稿做了');
      p.write('y');
      await p.waitFor('已批准');
      const approved = await until(async () => {
        const { task } = await w.capJson<{ task: Task }>`task get ${api.id}`;
        return task.phase === 'approved' ? task : undefined;
      });
      expect(approved.phase).toBe('approved');
      p.kill();
    });

    test("the person's own draft: the card approves or comments, n does not go to Captain", async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'自己拆的'} --phase draft`;
      await w.capJson`task new ${'第一步'} --parent ${root.id} --brief ${'做'} --acceptance ${'好了'}`;
      await w.capJson`plan submit ${root.id}`;
      await openReview(w, root.id);

      const p = ptyCapi(w, ['panel', 'task', root.id], { cols: 150, rows: 40 });
      const card = await p.waitFor('y 批准  2 去 plan 页评论');
      expect(card).not.toContain('打回给 captain');
      p.write('n');
      await p.waitFor('这是你自己拆的计划');
      const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
      expect(items.some((m) => m.body.includes('[plan sent back]'))).toBe(false);
      p.write('2');
      await p.waitFor('PLAN.md');
      p.kill();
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

      const p = ptyCapi(w, ['panel', 'task', root.id], { cols: 150, rows: 40 });
      await p.waitFor('有 2 个拆分方案没选');
      // Walk the tree until p arms 方案乙; p elsewhere does nothing.
      for (let i = 0; i < 8; i++) {
        p.write('p');
        const armed = await p
          .waitFor((s) => s.includes('再按一次 p，选「方案乙'), 1_000)
          .then(() => true)
          .catch(() => false);
        if (armed) break;
        p.write('j');
      }
      await p.waitFor('再按一次 p，选「方案乙');
      p.write('p');
      await p.waitFor('已选「方案乙');
      const kept = await until(async () => {
        const { nodes } = await w.capJson<{
          nodes: (Task & { depth: number })[];
        }>`task tree --depth 5`;
        return nodes.some((n) => n.title === '乙一' && n.parentId === root.id) ? nodes : undefined;
      });
      expect(kept.map((n) => n.title)).toEqual(['导出改版', '乙一']);
      p.kill();
    });
  },
);
