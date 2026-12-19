// The plan review of the v2 task page (V2-RUST §4, old cases tui-plan-tab and tui-plan-comments):
// PLAN.md rendered and as source, plan-tree facts only, Confluence-style comments on lines and
// nodes, reply, resolve/reopen, orphaned threads, `y` twice approves and warns about open comments,
// and a leaf missing acceptance is named at the first `y`
// (plan-approve-confirm.test.ts). Tab 2 of `capi panel task <root>` in a real
// pty against a real daemon.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CommentThread, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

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

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;
const threads = async (w: World, rootId: string) =>
  (await w.capJson<{ threads: CommentThread[] }>`comment list --root-id ${rootId}`).threads;

function click(p: PtyCapi, text: string): void {
  const { x, y } = p.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  p.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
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

/** Tab 2 of the task page. */
async function openPlan(p: PtyCapi): Promise<PtyCapi> {
  await p.waitFor('1 任务');
  p.write('2');
  await p.waitFor('PLAN.md');
  return p;
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'task page plan tab',
  { timeout: 120_000 },
  () => {
    test('Chinese plan: generated headings in Chinese, CJK wraps between characters', async () => {
      // #267 and #269 (v2 dogfood): `Done when` / `Plan` in a Chinese plan, and a row that broke at
      // the last ASCII space so 「OLD_NOTES.txt。规则…」 went to the next row, leaving it half empty.
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'清理笔记'} --phase draft`;
      await w.capJson<{
        task: Task;
      }>`task new ${'删旧笔记'} --parent ${root.id} --brief ${'删除仓库里的 OLD_NOTES.txt。规则：删之前必须先用 capi ask 问用户'} --acceptance ${'文件不在了'}`;
      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 120, rows: 40 }));
      const s = await p.waitFor('完成条件');
      expect(s).toContain('计划');
      expect(s).toContain('还没有计划说明。');
      expect(s).not.toContain('Done when');
      expect(s).not.toContain('No plan prose yet.');
      const row = s.split('\n').find((l) => l.includes('删除仓库里的'));
      expect(row).toContain('OLD_NOTES.txt。');
      p.write('s');
      await p.waitFor('**Done when**');
    });

    test('w opens the prose in $EDITOR and saves what it wrote', async () => {
      // Audit 12/19 (TUI.md §3): plan.setProse had no way in from the TUI.
      const w = await world({ agents: { captain: 'idle' } });
      const { root } = await draftTree(w);
      const editor = join(w.home, 'editor.sh');
      writeFileSync(editor, '#!/bin/sh\nprintf "先做接口，再做页面。\\n" > "$1"\n', {
        mode: 0o755,
      });
      const p = await openPlan(
        ptyCapi(w, ['panel', 'task', root.id], { cols: 120, rows: 40 }, { EDITOR: editor }),
      );
      await p.waitFor('还没有计划说明。');
      p.write('w');
      await p.waitFor('先做接口，再做页面。');
      const plan = await until(async () => {
        const g = await w.capJson<{ plan: { prose: string } | null }>`plan get ${root.id}`;
        return g.plan?.prose.includes('先做接口') ? g.plan : undefined;
      });
      expect(plan.prose.trim()).toBe('先做接口，再做页面。');
    });

    test('PLAN.md rendered and as source, plan tree facts, y y approves', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { root, a } = await draftTree(w);
      await w.capJson`task set ${a.id} --size M --model sonnet --expect-version ${a.version}`;
      const prose = join(w.home, 'prose.md');
      writeFileSync(prose, '## 目标\n\n- **先**做接口\n- 再做页面\n\n```\n[api] --> [page]\n```\n');
      await w.capJson`plan prose ${root.id} --prose-file ${prose} --expect-version 0`;

      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 160, rows: 44 }));
      let s = await p.waitFor('• 先做接口');
      // Rendered: no markup, the diagram as it is, the generated task part with its facts.
      expect(s).toContain('[api] --> [page]');
      expect(s).not.toContain('## 目标');
      expect(s).toContain('size M · model sonnet');
      // The plan tree: plan-time facts, no run state.
      expect(s).toContain('sonnet · 大小 M');
      expect(s).toContain('📝 后端接口');
      expect(s).toContain('y×2 批准');

      p.write('s');
      s = await p.waitFor('## 目标');
      expect(s).toContain('**先**做接口');
      p.write('s');
      await p.waitFor('• 先做接口');

      // PLAN.md follows the tree: an edit made elsewhere shows up.
      const fresh = await getTask(w, a.id);
      await w.capJson`task set ${a.id} --size L --expect-version ${fresh.version}`;
      await p.waitFor('size L · model sonnet');

      // The tree takes the plan editing keys (the frame's); the hint says which.
      p.write('\t');
      await p.waitFor('o 模型 · E effort');
      // The plan tree's edit keys are the task page's own: o steps the model, PLAN.md follows.
      p.write('j');
      p.write('o');
      await until(async () => ((await getTask(w, a.id)).model === 'opus' ? true : undefined));
      await p.waitFor('size L · model opus');

      // y twice approves the draft part.
      p.write('y');
      await p.waitFor('再按一次 y 批准「登录改版」');
      expect((await getTask(w, root.id)).phase).toBe('draft');
      p.write('y');
      await until(async () => ((await getTask(w, a.id)).phase === 'approved' ? true : undefined));
      await p.waitFor('📋 后端接口');
      p.kill();
    });

    test('a long Chinese comment wraps in the input and keeps its first characters', async () => {
      // #307 (v2 dogfood r2): the one-row input scrolled its start out of sight.
      const w = await world({ agents: { captain: 'idle' } });
      const { root } = await draftTree(w);
      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 120, rows: 40 }));
      await p.waitFor('重试三次再报错');
      click(p, '重试三次再报错');
      p.write('c');
      await p.waitFor('评论「重试三次再报错」');
      const long = `请改树：${'文档和示例不用等实现做完'.repeat(6)}`;
      p.write(long);
      const s = await p.waitFor((t) => t.includes('请改树：') && t.includes('实现做完'));
      expect(s).toContain('评论「重试三次再报错」：请改树：');
      p.write('\r');
      await until(async () =>
        (await threads(w, root.id)).some((t) => t.comments[0]?.body === long) ? true : undefined,
      );
      p.kill();
    });

    test('line and node comments, reply, resolve/reopen, orphaned, approve warns', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { root, a, b } = await draftTree(w);
      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 170, rows: 46 }));
      await p.waitFor('重试三次再报错');

      // c on a brief line: the thread quotes that field's text.
      click(p, '重试三次再报错');
      p.write('c');
      await p.waitFor('评论「重试三次再报错」');
      p.write('五次吧\r');
      const t1 = await until(async () =>
        (await threads(w, root.id)).find((t) => t.taskId === a.id),
      );
      expect(t1).toMatchObject({ field: 'brief', quote: '重试三次再报错', state: 'open' });
      let s = await p.waitFor('💬 你：五次吧');
      expect(s).toContain('▌');
      expect(s).toContain('💬1 后端接口');

      // c on a plan tree node comments the whole node.
      click(p, '📝 登录页面');
      p.write('c');
      await p.waitFor('评论「登录页面」这个节点');
      p.write('拆成两个\r');
      await until(async () =>
        (await threads(w, root.id)).some((t) => t.taskId === b.id && t.field === 'node')
          ? true
          : undefined,
      );
      await p.waitFor('💬1 登录页面');
      await p.waitFor('💬 （整个节点）你：拆成两个');

      // r replies, x resolves, x again reopens.
      click(p, '💬 你：五次吧');
      p.write('r');
      await p.waitFor('回复这条评论');
      p.write('好的\r');
      await p.waitFor('↳ 你：好的');
      p.write('x');
      await until(async () =>
        (await threads(w, root.id)).find((t) => t.id === t1.id)?.state === 'resolved'
          ? true
          : undefined,
      );
      s = await p.waitFor('✓ 已解决 · 你：五次吧（2 条）');
      expect(s).not.toContain('💬1 后端接口');
      click(p, '✓ 已解决');
      p.write('x');
      await p.waitFor('💬1 后端接口');

      // The quoted text changes: the thread is kept, as orphaned, apart from the document.
      const fresh = await getTask(w, a.id);
      await w.capJson`task set ${a.id} --brief ${'指数退避'} --expect-version ${fresh.version}`;
      s = await p.waitFor('找不到原文的评论');
      expect(s).toContain('💬 「重试三次再报错」你：五次吧');

      // Approving here says what it approves over.
      p.write('y');
      await p.waitFor('还有 2 条评论没解决。再按一次 y 照样批准');
      p.kill();
    });
  },
);
