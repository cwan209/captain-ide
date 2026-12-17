// Approving a draft tree from `capi tui`: the plan review is in Needs you, `]` opens the tree with the
// review card, `n` sends it back to Captain with a note, `y` approves it.
import type { Ask, CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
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

describe.skipIf(!realDaemonAvailable())('capi tui: plan review', { timeout: 120_000 }, () => {
  test('Needs you → draft tree → n sends it back with a note → y approves the revised plan', async () => {
    const w = await world({ agents: { captain: 'idle' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'登录改版'} --phase draft`;
    const { task: api } = await w.capJson<{
      task: Task;
    }>`task new ${'后端接口'} --parent ${root.id} --brief ${'加 /login'} --acceptance ${'测试通过'}`;
    const { task: page } = await w.capJson<{
      task: Task;
    }>`task new ${'登录页面'} --parent ${root.id} --brief ${'做表单'}`;
    await w.capJson`plan submit ${root.id}`;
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
    await tui.waitFor('captain：页面按设计稿做了');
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
});
