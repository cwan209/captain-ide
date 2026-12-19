// ^b c's 直接跑 / 先做计划 choice (Luke 12/19: whether new work is planned first was only Captain's
// sizing guess, and ^b c always made a draft). 直接跑 approves the new task at once, the plan tab's
// y y, so the scheduler starts its worker like any one-step plan. 先做计划 (the default) is covered
// by task-page's "^b c makes a one-step draft" case.
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';
import { stopMuxServer } from '../../mux.ts';

const servers: string[] = [];

afterEach(async () => {
  for (const sock of servers.splice(0)) {
    try {
      stopMuxServer(sock);
    } catch {
      // already gone
    }
  }
  await closeAllWorlds();
});

const PREFIX = '\x02';
const SIZE = { cols: 200, rows: 50 };

async function until<T>(fn: () => Promise<T | undefined>, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 ^b c: run now or plan first',
  { timeout: 120_000 },
  () => {
    test('直接跑 needs brief and acceptance, approves the task and its worker starts', async () => {
      const w = await world({
        agents: { worker: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('还没有任务');
      tui.write(`${PREFIX}c`);
      await tui.waitFor('新主任务');
      const answer = async (text: string) => {
        tui.write(text);
        await tui.waitFor(`> ${text}`);
        tui.write('\r');
      };
      await answer('Run 任务');
      await tui.waitFor('「Run 任务」怎么开始');
      await tui.waitFor('▸ 1 先做计划');
      tui.write('2');
      await tui.waitFor('▸ 2 直接跑');
      tui.write('\r');
      await tui.waitFor('要做什么（brief；直接跑必须写）');
      // Empty is refused here: the task is approved as soon as the form ends.
      tui.write('\r');
      await tui.waitFor('直接跑要马上批准，这一项不能空');
      await answer('写一个脚本');
      await tui.waitFor('怎样算完成（验收标准；直接跑必须写）');
      await answer('脚本能跑');

      // Its window opens on the page, and the scheduler starts a worker without a plan review.
      await tui.waitFor('1 任务');
      const made = await until(async () => {
        const { nodes } = await w.capJson<{ nodes: TaskNode[] }>`task tree --depth 2`;
        return nodes.find((t) => t.title === 'Run 任务');
      });
      const task = await until(async () => {
        const { task: t } = await w.capJson<{ task: Task }>`task get ${made.id}`;
        return t.phase === 'approved' ? t : undefined;
      });
      expect([task.brief, task.acceptance]).toEqual(['写一个脚本', '脚本能跑']);
      const runs = await until(async () => {
        const { items } = await w.capJson<{ items: Run[] }>`run list --task-id ${made.id}`;
        return items.length > 0 ? items : undefined;
      });
      expect(runs.map((r) => r.role)).toEqual(['worker']);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
