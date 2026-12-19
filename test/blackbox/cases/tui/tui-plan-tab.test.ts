// The plan tab of `capi tui` (#162): PLAN.md (prose + the generated task part) rendered, `s` for the
// source, the plan tree with plan-time facts only, edits there regenerate PLAN.md, `y` twice
// approves. Reached with `2` and from the Links 计划 row. Real pty, real daemon.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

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

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

// Covered for the Rust capi by tui-v2/panel-plan.test.ts; this still guards the frozen TS TUI.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: plan tab',
  { timeout: 120_000 },
  () => {
    test('PLAN.md rendered and as source, plan tree facts, edits regenerate it, y y approves', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'登录改版'} --phase draft`;
      const { task: api } = await w.capJson<{
        task: Task;
      }>`task new ${'后端接口'} --parent ${root.id} --brief ${'加 /login'} --acceptance ${'测试通过'}`;
      await w.capJson`task new ${'登录页面'} --parent ${root.id} --brief ${'做表单'} --acceptance ${'能登录'}`;
      await w.capJson`task set ${api.id} --size M --model sonnet --expect-version ${api.version}`;
      const prose = join(w.home, 'prose.md');
      writeFileSync(prose, '## 目标\n\n- **先**做接口\n- 再做页面\n\n```\n[api] --> [page]\n```\n');
      await w.capJson`plan prose ${root.id} --prose-file ${prose} --expect-version 0`;

      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 44 });
      await tui.waitFor('登录改版');
      tui.write('\r');
      await tui.waitFor('1 任务');
      tui.write('2');
      let s = await tui.waitFor('• 先做接口');
      // Rendered: no markup, the diagram as it is, the generated task part with its facts.
      expect(s).toContain('[api] --> [page]');
      expect(s).not.toContain('## 目标');
      expect(s).toContain('size M · model sonnet');
      // The plan tree: plan-time facts, no run state.
      expect(s).toContain('sonnet · 大小 M');
      expect(s).toContain('📝 后端接口');

      tui.write('s');
      s = await tui.waitFor('## 目标');
      expect(s).toContain('**先**做接口');
      tui.write('s');
      await tui.waitFor('• 先做接口');

      // The tree takes the plan keys; PLAN.md follows the tree.
      tui.write('\t');
      tui.write('j');
      await tui.waitFor('o 模型 · E effort');
      tui.write('s');
      await until(async () => ((await getTask(w, api.id)).size === 'L' ? true : undefined));
      await tui.waitFor('size L · model sonnet');

      // y twice approves the draft part.
      tui.write('y');
      await tui.waitFor('再按一次 y 批准「登录改版」');
      expect((await getTask(w, root.id)).phase).toBe('draft');
      tui.write('y');
      await until(async () => ((await getTask(w, api.id)).phase === 'approved' ? true : undefined));
      await tui.waitFor('📋 后端接口');

      // Back on tab 1, the Links 计划 row opens the plan again.
      tui.write('1');
      await tui.waitFor('PLAN.md');
      tui.write('\t');
      for (let i = 0; i < 6; i++) tui.write('j');
      tui.write('p');
      await tui.waitFor('• 先做接口');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
