// Comments on a plan in `capi tui` (#164): c on a PLAN.md line (or a v-selection) opens a thread on
// that field's text, c on a plan tree node comments the node (💬N); threads show under their line;
// r replies, x resolves and reopens; a thread whose text is gone shows as orphaned; the plan review
// card counts what's open; Captain's reply and resolve show up. Real pty, real daemon, fake agents.
import type { CommentThread, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

async function until<T>(fn: () => Promise<T | undefined>, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const threads = async (w: World, rootId: string) =>
  (await w.capJson<{ threads: CommentThread[] }>`comment list --root-id ${rootId}`).threads;

function click(tui: PtyCapi, text: string): void {
  const { x, y } = tui.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
}

async function draftTree(w: World) {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'登录改版'} --phase draft`;
  const { task: a } = await w.capJson<{
    task: Task;
  }>`task new ${'后端接口'} --parent ${root.id} --brief ${'重试三次再报错'} --acceptance ${'测试通过'}`;
  const { task: b } = await w.capJson<{
    task: Task;
  }>`task new ${'登录页面'} --parent ${root.id} --brief ${'做表单'} --acceptance ${'能登录'}`;
  return { root, a, b };
}

/** Open the tree's plan tab. */
async function openPlan(tui: PtyCapi): Promise<void> {
  await tui.waitFor('登录改版');
  tui.write('\r');
  await tui.waitFor('1 任务');
  tui.write('2');
  await tui.waitFor('重试三次再报错');
}

// Covered for the Rust capi by tui-v2/panel-plan.test.ts; this still guards the frozen TS TUI.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: plan comments',
  { timeout: 120_000 },
  () => {
    test('line and node comments, reply, resolve/reopen, orphaned, the review card count', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { root, a, b } = await draftTree(w);
      const tui = ptyCapi(w, ['tui'], { cols: 170, rows: 46 });
      await openPlan(tui);

      // c on a brief line: the thread quotes that field's text.
      click(tui, '重试三次再报错');
      tui.write('c');
      await tui.waitFor('评论「重试三次再报错」');
      tui.write('五次吧\r');
      const t1 = await until(async () =>
        (await threads(w, root.id)).find((t) => t.taskId === a.id),
      );
      expect(t1).toMatchObject({ field: 'brief', quote: '重试三次再报错', state: 'open' });
      let s = await tui.waitFor('💬 你：五次吧');
      expect(s).toContain('▌');
      expect(s).toContain('💬1 后端接口');

      // c on a plan tree node comments the whole node.
      tui.write('\t');
      click(tui, '📝 登录页面');
      tui.write('c');
      await tui.waitFor('评论「登录页面」这个节点');
      tui.write('拆成两个\r');
      await until(async () =>
        (await threads(w, root.id)).some((t) => t.taskId === b.id && t.field === 'node')
          ? true
          : undefined,
      );
      await tui.waitFor('💬1 登录页面');
      await tui.waitFor('💬 （整个节点）你：拆成两个');

      // r replies, x resolves, x again reopens.
      click(tui, '💬 你：五次吧');
      tui.write('r');
      await tui.waitFor('回复这条评论');
      tui.write('好的\r');
      await tui.waitFor('↳ 你：好的');
      tui.write('x');
      await until(async () =>
        (await threads(w, root.id)).find((t) => t.id === t1.id)?.state === 'resolved'
          ? true
          : undefined,
      );
      s = await tui.waitFor('✓ 已解决 · 你：五次吧（2 条）');
      expect(s).toContain('后端接口');
      expect(s).not.toContain('后端接口 💬');
      click(tui, '✓ 已解决');
      tui.write('x');
      await tui.waitFor('💬1 后端接口');

      // The quoted text changes: the thread is kept, as orphaned, apart from the document.
      const fresh = (await w.capJson<{ task: Task }>`task get ${a.id}`).task;
      await w.capJson`task set ${a.id} --brief ${'指数退避'} --expect-version ${fresh.version}`;
      s = await tui.waitFor('找不到原文的评论');
      expect(s).toContain('💬 「重试三次再报错」你：五次吧');

      // Approving on the plan tab says what it approves over (Mac mini 12/17).
      tui.write('y');
      await tui.waitFor('还有 2 条评论没解决。再按一次 y 照样批准');

      // The plan review card on tab 1 counts the open threads.
      await w.capJson`plan submit ${root.id}`;
      tui.write('1');
      tui.write(']');
      await tui.waitFor('💬 2 条评论没解决');

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test("Captain's reply and resolve show under the line", async () => {
      const w = await world({
        agents: { captain: 'captain-comments' },
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '300' },
      });
      const { root } = await draftTree(w);
      const tui = ptyCapi(w, ['tui'], { cols: 170, rows: 46 });
      await openPlan(tui);
      tui.write('j');
      click(tui, '重试三次再报错');
      tui.write('vjc');
      await tui.waitFor('评论「重试三次再报错」');
      tui.write('五次吧\r');
      await until(async () =>
        (await threads(w, root.id)).some((t) => t.state === 'resolved') ? true : undefined,
      );
      // Captain rewrote the brief, replied and resolved: one folded line with both comments.
      await tui.waitFor('✓ 已解决 · 你：五次吧（2 条）');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
