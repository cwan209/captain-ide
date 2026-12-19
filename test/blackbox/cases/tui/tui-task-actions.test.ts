// Task actions in `capi tui` (m or right-click on a node): start/stop/rerun a run, done/cancel/
// blocked/reopen, verify, add a child, edit title/brief/acceptance/model, archive and delete (both
// confirmed twice). Through a real pty against a real daemon; runs with CAPTAIN_BLACKBOX_REAL=1.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_U = '\x15';

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

function click(tui: PtyCapi, text: string, button = 0): void {
  const { x, y } = tui.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<${String(button)};${at}M`);
  tui.write(`\x1b[<${String(button)};${at}m`);
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

const runsOf = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${id}`).items;

const nodes = async (w: World, archived = false) =>
  (
    await w.capJson<{
      nodes: TaskNode[];
    }>`task tree --depth 8 --include-archived ${archived ? 'true' : 'false'}`
  ).nodes;

/**
 * m on the selection, then click the item (the screen must show it first). A wait after a pick must
 * name the prompt itself ("改名：", "改 brief（"), not the menu label, which is still on screen.
 */
async function pick(tui: PtyCapi, label: string): Promise<void> {
  tui.write('m');
  await tui.waitFor(label);
  click(tui, label);
}

// The Rust capi has the v2 TUI instead: tui-v2/task-page.test.ts covers this there.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: task actions',
  { timeout: 150_000 },
  () => {
    test('run, state, edit and structure actions from the menu', async () => {
      const w = await world({ agents: { worker: 'answer', verifier: 'verify-pass' } });
      writeFileSync(
        join(w.home, 'config.json'),
        JSON.stringify({ verify: { commands: ['true'] } }),
      );
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Ops A'} --brief ${'do it'} --acceptance ${'it works'}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('▸ ⚪ Ops A');

      // Start, stop.
      await pick(tui, '启动 run');
      const run = await until(async () =>
        (await runsOf(w, task.id)).find((r) => r.endedAt === null),
      );
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      await pick(tui, '停止 run');
      await until(async () =>
        (await runsOf(w, task.id)).every((r) => r.endedAt !== null) ? true : undefined,
      );

      // Rerun on another model.
      await pick(tui, '换模型重跑…');
      await tui.waitFor('用这个模型重跑');
      tui.write(`${CTRL_U}sonnet\r`);
      const rerun = await until(async () =>
        (await runsOf(w, task.id)).find((r) => r.endedAt === null && r.model === 'sonnet'),
      );
      await w.capJson`wait --any ${rerun.id}:idle --timeout 30s`;
      await pick(tui, '停止 run');
      await until(async () =>
        (await runsOf(w, task.id)).every((r) => r.endedAt !== null) ? true : undefined,
      );

      // Done, reopen, blocked.
      await pick(tui, '标为完成');
      await until(async () => ((await getTask(w, task.id)).intent === 'done' ? true : undefined));
      await pick(tui, '重新打开');
      await until(async () => ((await getTask(w, task.id)).intent === 'todo' ? true : undefined));
      await pick(tui, '标为卡住');
      await until(async () =>
        (await getTask(w, task.id)).intent === 'blocked' ? true : undefined,
      );

      // Edits: brief keeps its line breaks through the one-line prompt.
      await pick(tui, '改 brief…');
      await tui.waitFor('改 brief（');
      tui.write(`${CTRL_U}line one\x1b\rline two\r`);
      await until(async () =>
        (await getTask(w, task.id)).brief === 'line one\nline two' ? true : undefined,
      );
      await pick(tui, '改验收标准…');
      await tui.waitFor('改验收标准（');
      tui.write(`${CTRL_U}tests pass\r`);
      await until(async () =>
        (await getTask(w, task.id)).acceptance === 'tests pass' ? true : undefined,
      );
      await pick(tui, '改模型…');
      await tui.waitFor('改模型（');
      tui.write(`${CTRL_U}opus\r`);
      await until(async () => ((await getTask(w, task.id)).model === 'opus' ? true : undefined));
      await pick(tui, '改名…');
      await tui.waitFor('改名：');
      tui.write(`${CTRL_U}Ops Renamed\r`);
      await until(async () =>
        (await getTask(w, task.id)).title === 'Ops Renamed' ? true : undefined,
      );

      // Child task.
      await pick(tui, '加子任务…');
      await tui.waitFor('下加子任务');
      tui.write('Child B\r');
      const child = await until(async () =>
        (await nodes(w)).find((n) => n.title === 'Child B' && n.parentId === task.id),
      );
      expect(child.parentId).toBe(task.id);

      // Verify: the verify commands run, then the verifier.
      await pick(tui, '验收（跑 verifier）');
      await until(async () => {
        const v = await w.capJson<{ items: { stage: string }[] }>`verdict list ${task.id}`;
        return v.items.some((x) => x.stage === 'commands') ? true : undefined;
      });

      // Cancel, then archive (asks twice).
      await tui.waitFor('▸ ');
      await pick(tui, '取消任务');
      await until(async () =>
        (await getTask(w, task.id)).intent === 'cancelled' ? true : undefined,
      );
      await pick(tui, '归档…');
      await tui.waitFor('再按 enter 确认归档');
      expect((await getTask(w, task.id)).archivedAt).toBeNull();
      tui.write('\r');
      await until(async () => ((await getTask(w, task.id)).archivedAt !== null ? true : undefined));
      tui.write('\x02d');
      expect(await tui.exited).toBe(0);
    });

    test('right-click → 删除 asks twice, stops the live run, then deletes for good', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Doomed'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Doomed 的树');
      click(tui, 'Doomed', 2);
      await tui.waitFor('删除…');
      click(tui, '删除…');
      // First pick only arms it and says what would go.
      await tui.waitFor('再按 enter 确认彻底删除');
      await tui.waitFor('不能恢复');
      expect((await nodes(w)).some((n) => n.id === task.id)).toBe(true);
      click(tui, '再按 enter 确认彻底删除');
      await until(async () =>
        (await nodes(w, true)).some((n) => n.id === task.id) ? undefined : true,
      );
      await tui.waitFor('已彻底删除');
      tui.write('\x02d');
      expect(await tui.exited).toBe(0);
    });
  },
);
