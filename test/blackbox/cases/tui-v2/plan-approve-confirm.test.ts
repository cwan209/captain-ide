// Approving a draft from the task page's plan tab takes two presses of `y` in a row (#247): the
// first one only arms. Anything between them (Esc, even one that only clears the notice; a click;
// another tab), a few seconds passing, or the tree or its comments changing meanwhile disarms it,
// so a lone `y` minutes later never approves. And a leaf without a brief or acceptance criteria
// is named at the first `y`, with where to fill it in, instead of a refusal after the second
// (#248). `capi panel task <root>` in a real pty against a real daemon; only the Rust capi has it.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const ESC = '\x1b';
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

async function draftTree(w: World) {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${'登录改版'} --phase draft`;
  const { task: a } = await w.capJson<{
    task: Task;
  }>`task new ${'后端接口'} --parent ${root.id} --brief ${'重试三次'} --acceptance ${'测试通过'}`;
  return { root, a };
}

async function openPlan(p: PtyCapi): Promise<PtyCapi> {
  await p.waitFor('1 任务');
  p.write('2');
  await p.waitFor('PLAN.md');
  await p.waitFor('📝 后端接口');
  return p;
}

/** Press `y` and wait for the page to answer it. */
async function y(p: PtyCapi): Promise<string> {
  p.write('y');
  return p.waitFor('再按一次 y');
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'plan tab: y twice in a row approves',
  { timeout: 120_000 },
  () => {
    test('Esc, a click or another tab between the two y disarms; a lone y only arms', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { root } = await draftTree(w);
      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 160, rows: 40 }));

      // The dogfood steps: y arms, Esc clears the notice, a later single y must not approve.
      await y(p);
      p.write(ESC);
      await p.waitFor((s) => !s.includes('再按一次 y'));
      await sleep(300);
      await y(p);
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');

      // A click in the document between them.
      p.write(ESC);
      await p.waitFor((s) => !s.includes('再按一次 y'));
      await y(p);
      const { x, y: row } = p.at('后端接口');
      const at = `${String(x + 1)};${String(row + 1)}`;
      p.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
      await sleep(300);
      await y(p);
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');

      // Another tab and back.
      p.write('1');
      await p.waitFor((s) => !s.includes('PLAN.md'));
      p.write('2');
      await p.waitFor('PLAN.md');
      await y(p);
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');

      // Two in a row still approve.
      p.write('y');
      await p.waitFor('已批准');
      expect((await getTask(w, root.id)).phase).toBe('approved');
      p.kill();
    });

    test('the second y re-asks after a few seconds or when the tree changed meanwhile', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { root, a } = await draftTree(w);
      const p = await openPlan(ptyCapi(w, ['panel', 'task', root.id], { cols: 160, rows: 40 }));

      await y(p);
      await sleep(6_000);
      p.write('y');
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');
      expect(p.screen()).toContain('再按一次 y');

      // Armed again by that y; Captain (here: the CLI) edits the tree before the second one.
      await w.capJson`task set ${a.id} --size L --expect-version ${a.version}`;
      await p.waitFor('size L');
      p.write('y');
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');
      expect(p.screen()).toContain('计划刚改过');

      p.write('y');
      await p.waitFor('已批准');
      expect((await getTask(w, root.id)).phase).toBe('approved');
      p.kill();
    });

    test('a leaf without acceptance criteria is named at the first y, nothing is armed', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'导出'} --phase draft`;
      await w.capJson`task new ${'格式'} --parent ${root.id} --brief ${'csv'}`;
      const p = ptyCapi(w, ['panel', 'task', root.id], { cols: 160, rows: 40 });
      await p.waitFor('1 任务');
      p.write('2');
      // Tab 1's tree shows 📝 格式 too: wait for the plan tab itself.
      await p.waitFor('PLAN.md');
      await p.waitFor('📝 格式');
      p.write('y');
      const s = await p.waitFor('「格式」缺完成条件');
      expect(s).toContain('改验收标准');
      expect(s).not.toContain('再按一次 y');
      p.write('y');
      await sleep(1_500);
      expect((await getTask(w, root.id)).phase).toBe('draft');
      p.kill();
    });
  },
);
