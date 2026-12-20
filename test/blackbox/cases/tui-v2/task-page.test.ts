// The task page in the v2 mux (V2-RUST §4, line T1): `capi panel task` left of the agent pane in a
// main task's window. Rewrites of the old TS TUI cases tui-plan-edit, tui-task-actions, tui-polish,
// tui-t3 (archived list, new main task, mouse, notifications) and runs/cost's TUI part, through
// `capi tui` in a real pty against a real daemon. Only the Rust capi has it.
//
// Dropped with v2 (the mux owns the terminal now): the chat dock and its scrolling/multi-line
// input (Captain is a real terminal), ^b , / ^b & / ^b : (rename and archive are in the menus; a
// shell pane is one ^b % away), and the TUI-drawn Home tree (the sidebar unfolds trees instead).
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task, TaskDep, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';
import { stopMuxServer } from '../../mux.ts';

const servers: string[] = [];

afterEach(async () => {
  // The mux server is detached from the test's pty on purpose; stop it by its socket.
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
const CTRL_U = '\x15';
const ESC = '\x1b';
// Wide enough that the page (38 % of the window) keeps whole notices on one line.
const SIZE = { cols: 200, rows: 50 };

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** An SGR 1006 report at a cell: button 0 left, 2 right. */
function clickAt(tui: PtyCapi, at: { x: number; y: number }, button = 0): void {
  const pos = `${String(at.x + 1)};${String(at.y + 1)}`;
  tui.write(`\x1b[<${String(button)};${pos}M\x1b[<${String(button)};${pos}m`);
}

function click(tui: PtyCapi, text: string, button = 0): void {
  clickAt(tui, tui.at(text), button);
}

/** Select a node by clicking its row in the tree (its title must be on screen once, there). */
async function select(tui: PtyCapi, title: string): Promise<void> {
  await tui.waitFor(title);
  // A second click on the same row within 400 ms is a double click, which focuses the agent pane:
  // never click a row that is already selected.
  if (selectedRow(tui).includes(title)) return;
  // The tree can still be redrawing (a node just added moves the rows below it), so a click can
  // land on the row that used to be there. Click again at the row's current place, but only once
  // the last click has visibly landed elsewhere: two clicks the page reads back to back on one row
  // are a double click, which focuses the agent pane.
  const end = Date.now() + 10_000;
  let before = selectedRow(tui);
  click(tui, title);
  for (;;) {
    await new Promise((r) => setTimeout(r, 100));
    const now = selectedRow(tui);
    if (now.includes(title)) return;
    if (Date.now() > end) throw new Error(`could not select ${title}; screen:\n${tui.screen()}`);
    if (now !== before) {
      before = now;
      click(tui, title);
    }
  }
}

/** The tree row marked as selected. */
function selectedRow(tui: PtyCapi): string {
  return (
    tui
      .screen()
      .split('\n')
      .find((l) => l.includes('▸')) ?? ''
  );
}

/**
 * m, then the item by keyboard: ↓ until the menu's ▸ is on it, ⏎. Keys reach the page in order
 * with everything else, and the marker is read back after each step, so items that change while
 * the page catches up (启动 run comes and goes) cannot make it land on a neighbour.
 */
async function pick(tui: PtyCapi, label: string): Promise<void> {
  tui.write('m');
  const marked = (s: string): string => {
    const lines = s.split('\n');
    const top = lines.findIndex((l) => l.includes('┌ 操作'));
    const box = top < 0 ? [] : lines.slice(top + 1);
    const bottom = box.findIndex((l) => l.includes('└'));
    // The ▸ can sit in the second column, so look anywhere inside the box.
    const line = box.slice(0, bottom < 0 ? box.length : bottom).find((l) => l.includes('▸')) ?? '';
    // Only the marked item: in two columns the same line holds the other column's item too.
    return /▸(.*?)(?: {3,}|│|$)/.exec(line)?.[1] ?? '';
  };
  await tui.waitFor((s) => s.includes('┌ 操作') && s.includes(label));
  const end = Date.now() + 15_000;
  for (;;) {
    const now = marked(tui.screen());
    if (now.includes(label)) break;
    if (Date.now() > end) throw new Error(`could not reach ${label}; screen:\n${tui.screen()}`);
    tui.write('\x1b[B');
    await tui.waitFor((s) => marked(s) !== now, 5_000);
  }
  tui.write('\r');
}

/** pick an item that asks twice, and wait for its question; the caller presses ⏎ again. */
async function pickArmed(tui: PtyCapi, label: string, armed: string): Promise<void> {
  await pick(tui, label);
  await tui.waitFor(armed);
}

/** `capi tui`, then ⏎ on the sidebar's selected task: its window, with the page focused. */
async function openPage(w: World, title: string): Promise<PtyCapi> {
  servers.push(`${w.home}/mux/sock`);
  const tui = ptyCapi(w, ['tui'], SIZE);
  await tui.waitFor(title);
  await tui.waitFor('m 操作');
  // The sidebar starts on its first task; click the wanted one first.
  click(tui, title);
  await sleep(300);
  tui.write('\r');
  await tui.waitFor('1 任务');
  await tui.waitFor((s) => s.includes('▸') && /^ 树/m.test(s));
  return tui;
}

async function detach(tui: PtyCapi): Promise<void> {
  tui.write(`${PREFIX}d`);
  expect(await tui.exited).toBe(0);
}

const tree = (w: World, archived = false) =>
  w.capJson<{
    nodes: TaskNode[];
    deps: TaskDep[];
  }>`task tree --depth 8 --include-archived ${archived ? 'true' : 'false'}`;

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

const taskWhere = (w: World, id: string, ok: (t: Task) => boolean) =>
  until(async () => {
    const t = await getTask(w, id);
    return ok(t) ? t : undefined;
  });

const runsOf = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --task-id ${id}`).items;

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page: editing the plan tree',
  { timeout: 150_000 },
  () => {
    test('fields, add child, move, dependencies, delete and refusals', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'计划根'} --phase draft`;
      const sub = async (title: string, parent: string) =>
        (await w.capJson<{ task: Task }>`task new ${title} --parent ${parent}`).task;
      const a = await sub('甲任务', root.id);
      const b = await sub('乙任务', root.id);
      const b1 = await sub('乙一任务', b.id);
      expect(a.phase).toBe('draft');

      const tui = await openPage(w, '计划根');

      // Size twice in a row: the second press steps from what the first one wrote.
      await select(tui, '甲任务');
      tui.write('ss');
      await taskWhere(w, a.id, (t) => t.size === 'M');
      await tui.waitFor('大小 → M');
      tui.write('o');
      await taskWhere(w, a.id, (t) => t.model === 'haiku');
      tui.write('E');
      await taskWhere(w, a.id, (t) => t.effort === 'low');
      // The detail shows the plan-time fields.
      await tui.waitFor('haiku · low · 大小 M');

      // Add a child.
      tui.write('+');
      await tui.waitFor('下加子任务');
      tui.write('甲一任务\r');
      const a1 = await until(async () =>
        (await tree(w)).nodes.find((n) => n.title === '甲一任务' && n.parentId === a.id),
      );

      // Move 乙一 under 甲: M on it, M on the new parent.
      await select(tui, '乙一任务');
      tui.write('M');
      await tui.waitFor('选新的上级再按 M');
      await select(tui, '甲任务');
      tui.write('M');
      await taskWhere(w, b1.id, (t) => t.parentId === a.id);
      await tui.waitFor('已把「乙一任务」移到「甲任务」下面');

      // Moving a node under its own child is refused before it reaches the daemon.
      await select(tui, '甲任务');
      tui.write('M');
      await tui.waitFor('📌 已标记「甲任务」');
      await select(tui, '甲一任务');
      tui.write('M');
      await tui.waitFor('不能把「甲任务」移到它自己下面');
      // Esc clears the notice, a second Esc the mark.
      tui.write(ESC);
      await sleep(300);
      tui.write(ESC);
      await tui.waitFor('已取消标记');
      expect((await getTask(w, a.id)).parentId).toBe(root.id);

      // 甲 blocks 乙; the same again removes it.
      await select(tui, '甲任务');
      tui.write('b');
      await tui.waitFor('选要等它的任务再按 b');
      await select(tui, '乙任务');
      tui.write('b');
      await until(async () =>
        (await tree(w)).deps.some((x) => x.blockerId === a.id && x.blockedId === b.id)
          ? true
          : undefined,
      );
      await tui.waitFor('⇠ 等 甲任务');
      await select(tui, '甲任务');
      tui.write('b');
      await tui.waitFor('选要等它的任务再按 b');
      await select(tui, '乙任务');
      tui.write('b');
      await until(async () => ((await tree(w)).deps.length === 0 ? true : undefined));

      // A parent waiting on its own child deadlocks: the daemon refuses, the page says why.
      await select(tui, '甲任务');
      tui.write('b');
      await tui.waitFor('选要等它的任务再按 b');
      await select(tui, '甲一任务');
      tui.write('b');
      await tui.waitFor('加不了：会卡死');
      expect((await tree(w)).deps).toHaveLength(0);
      // The mark stays for another target; Esc drops it.
      expect(tui.screen()).toContain('📌 甲任务');
      tui.write(ESC);
      await sleep(300);
      tui.write(ESC);
      await tui.waitFor('已取消标记');

      // Changed elsewhere: the next press steps from what is stored (L → default).
      const now = await getTask(w, a.id);
      await w.capJson`task set ${a.id} --size L --expect-version ${now.version}`;
      await select(tui, '甲任务');
      await tui.waitFor('大小 L');
      tui.write('s');
      await taskWhere(w, a.id, (t) => t.size === null);
      await tui.waitFor('大小 → 默认');

      // d d on a draft subtree deletes it for good; the first d only arms it.
      tui.write('d');
      await tui.waitFor('再按一次 d 删掉「甲任务」和下面 2 个子任务');
      expect((await tree(w)).nodes.some((n) => n.id === a.id)).toBe(true);
      tui.write('d');
      await until(async () => {
        const all = (await tree(w, true)).nodes.map((n) => n.id);
        return [a.id, a1.id, b1.id].every((id) => !all.includes(id)) ? true : undefined;
      });
      await tui.waitFor('已删掉「甲任务」');
      await detach(tui);
    });

    test('d d on an approved subtree archives it instead (restorable)', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'已批准的根'}`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'已批准的子任务'} --parent ${root.id}`;
      expect(kid.phase).toBe('approved');
      const tui = await openPage(w, '已批准的根');
      await select(tui, '已批准的子任务');
      tui.write('d');
      await tui.waitFor('再按一次 d 归档「已批准的子任务」');
      tui.write('d');
      await taskWhere(w, kid.id, (t) => t.archivedAt !== null);
      await tui.waitFor('已归档「已批准的子任务」');
      await detach(tui);
    });
  },
);

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page: task actions',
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
      const tui = await openPage(w, 'Ops A');

      // Start, stop.
      await pick(tui, '启动 run');
      const run = await until(async () =>
        (await runsOf(w, task.id)).find((r) => r.endedAt === null),
      );
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      // Text meant for the agent that lands on the page stops and starts nothing: m opens the
      // menu (停止 run first), the next letter closes it, a lone t only asks, ⏎ goes to the agent.
      tui.write('mhi there \r');
      await new Promise((r) => setTimeout(r, 1_500));
      expect((await runsOf(w, task.id)).map((r) => r.endedAt)).toEqual([null]);
      // Back on the page.
      click(tui, 'Ops A');
      await tui.waitFor('m 操作');

      await pickArmed(tui, '停止 run', '再按 enter 停掉「Ops A」的 run');
      expect((await runsOf(w, task.id)).map((r) => r.endedAt)).toEqual([null]);
      tui.write('\r');
      await until(async () =>
        (await runsOf(w, task.id)).every((r) => r.endedAt !== null) ? true : undefined,
      );
      // The page has seen it too: otherwise its next menu still warns about a live run.
      await tui.waitFor('· 已结束');

      // Rerun on another model.
      await pick(tui, '换模型重跑…');
      await tui.waitFor('用这个模型重跑');
      tui.write(`${CTRL_U}sonnet\r`);
      const rerun = await until(async () =>
        (await runsOf(w, task.id)).find((r) => r.endedAt === null && r.model === 'sonnet'),
      );
      await w.capJson`wait --any ${rerun.id}:idle --timeout 30s`;
      await pickArmed(tui, '停止 run', '再按 enter 停掉');
      tui.write('\r');
      await until(async () =>
        (await runsOf(w, task.id)).every((r) => r.endedAt !== null) ? true : undefined,
      );
      // The page has seen it too: otherwise its next menu still warns about a live run.
      await tui.waitFor('· 已结束');
      // The question the second ⏎ answered gives way to its result.
      await tui.waitFor((s) => !s.includes('再按 enter 停掉'));

      // Done, reopen, blocked.
      await pick(tui, '标为完成');
      await until(async () => ((await getTask(w, task.id)).intent === 'done' ? true : undefined));
      await pick(tui, '重新打开');
      await until(async () => ((await getTask(w, task.id)).intent === 'todo' ? true : undefined));
      await pick(tui, '标为卡住');
      await until(async () =>
        (await getTask(w, task.id)).intent === 'blocked' ? true : undefined,
      );

      // Edits: brief keeps its line breaks through the one-line prompt (⌥⏎).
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
      await until(async () =>
        (await tree(w)).nodes.find((n) => n.title === 'Child B' && n.parentId === task.id),
      );

      // Verify: the verify commands run, then the verifier. The root is selected again first.
      await select(tui, 'Ops Renamed');
      await pick(tui, '验收（跑 verifier）');
      await until(async () => {
        const v = await w.capJson<{ items: { stage: string }[] }>`verdict list ${task.id}`;
        return v.items.some((x) => x.stage === 'commands') ? true : undefined;
      });

      // Cancel, then archive (asks twice).
      await pickArmed(tui, '取消任务', '再按 enter 取消');
      tui.write('\r');
      await until(async () =>
        (await getTask(w, task.id)).intent === 'cancelled' ? true : undefined,
      );
      await pick(tui, '归档…');
      await tui.waitFor('再按 enter 确认归档');
      expect((await getTask(w, task.id)).archivedAt).toBeNull();
      tui.write('\r');
      await until(async () => ((await getTask(w, task.id)).archivedAt !== null ? true : undefined));
      await detach(tui);
    });

    test('right-click → 删除 asks twice, stops the live run, then deletes for good', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Doomed'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      const tui = await openPage(w, 'Doomed');
      // The root row is the selected one; the title also shows in the top bar, so aim at ▸.
      clickAt(tui, tui.at('▸'), 2);
      await tui.waitFor('删除…');
      click(tui, '删除…');
      // The first pick only arms it and says what would go.
      await tui.waitFor('再按 enter 确认彻底删除');
      await tui.waitFor('先停掉 1 个 run');
      expect((await tree(w)).nodes.some((n) => n.id === task.id)).toBe(true);
      click(tui, '删除…');
      await until(async () =>
        (await tree(w, true)).nodes.some((n) => n.id === task.id) ? undefined : true,
      );
      await detach(tui);
    });
  },
);

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page: detail, cost and mouse',
  { timeout: 120_000 },
  () => {
    test('evidence shows a running check, then its verdict; a long title shows whole', async () => {
      const w = await world({ agents: { verifier: 'verify-slow' } });
      const title =
        'Write the migration guide for moving every repository in the workspace to the new layout';
      const { task } = await w.capJson<{ task: Task }>`task new ${title}`;
      const tui = await openPage(w, 'Write the migration');
      // The detail wraps the title instead of cutting it.
      await tui.waitFor('the new layout');

      await w.capJson`task verify ${task.id}`;
      await tui.waitFor('🔍 检查中…');
      await tui.waitFor((s) => s.includes('证据 PASS 2/2') && !s.includes('🔍 检查中…'), 60_000);

      // Again: a re-check hides the old PASS while it runs.
      await w.capJson`task verify ${task.id}`;
      await tui.waitFor((s) => s.includes('🔍 检查中…') && !s.includes('证据 PASS 2/2'));
      await tui.waitFor((s) => s.includes('证据 PASS 2/2'), 60_000);
      await detach(tui);
    });

    test('the sidebar and the page show the tree cost', async () => {
      const w = await world({ agents: { worker: 'spend' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cost tree'}`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'Spender'} --parent ${root.id} --phase approved`;
      const { run } = await w.capJson<{ run: Run }>`run start ${kid.id}`;
      await until(async () => {
        const r = (await w.capJson<{ items: Run[] }>`run list --task-id ${kid.id}`).items;
        return r.find((x) => x.id === run.id)?.costUsd === 0.25 ? true : undefined;
      });
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      const home = await tui.waitFor('~$0.25');
      expect(home).toMatch(/Cost tree.*0\/1 ~\$0\.25/);
      tui.write('\r');
      const page = await tui.waitFor('1 任务');
      await tui.waitFor('花费 ~$0.25（全在子任务）');
      expect(tui.screen()).toMatch(/Cost tree · .* 0\/1 · ~\$0\.25/);
      expect(page).toContain('1 任务');
      await detach(tui);
    });

    test('mouse: click selects, double-click goes to the agent, right-click menu, tabs', async () => {
      const w = await world();
      const { task: beta } = await w.capJson<{ task: Task }>`task new ${'Beta 任务'}`;
      await w.capJson`task new ${'Beta 子任务'} --parent ${beta.id}`;
      const tui = await openPage(w, 'Beta 任务');
      // The page asks the terminal for SGR mouse reports.
      expect(tui.raw()).toContain('\x1b[?1006h');

      await select(tui, 'Beta 子任务');
      click(tui, 'Beta 子任务', 2);
      const menu = await tui.waitFor('换模型重跑…');
      expect(menu).toContain('加子任务…');
      tui.write(ESC);
      await tui.waitFor((s) => !s.includes('换模型重跑…'));

      // Double-click: the keyboard goes to the agent pane; the page shows the selection.
      // Both clicks in one write, as a fast double click arrives: written apart, a starved machine
      // can space them past the 400 ms a double click may take.
      const at = tui.at('Beta 子任务');
      const pos = `${String(at.x + 1)};${String(at.y + 1)}`;
      tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m`.repeat(2));
      // The focus moves through the mux, which under load took longer than the fixed 500 ms this
      // waited before. `z` means nothing to the page, so type it until the agent pane echoes it.
      const typed = (s: string) => /^> *z+ *$/m.test(s);
      const end = Date.now() + 15_000;
      while (!typed(tui.screen())) {
        if (Date.now() > end)
          throw new Error(`keys never reached the agent pane:\n${tui.screen()}`);
        tui.write('z');
        await sleep(300);
      }
      // Keys now reach the agent pane, not the page: m opens no menu.
      tui.write('m');
      await tui.waitFor((s) => /^> *z+m *$/m.test(s));
      expect(tui.screen()).not.toContain('换模型重跑…');
      await detach(tui);
    });
  },
);

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 mux keys: archived list, new main task, notifications',
  { timeout: 120_000 },
  () => {
    test('^b h: archived tasks with their tree; r restores, D twice deletes for good', async () => {
      const w = await world();
      const { task: keep } = await w.capJson<{ task: Task }>`task new ${'Keep 任务'}`;
      const { task: old } = await w.capJson<{ task: Task }>`task new ${'Old 任务'}`;
      await w.capJson`task new ${'Old 子任务'} --parent ${old.id}`;
      await w.capJson`task archive ${old.id}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('Keep 任务');
      expect(tui.screen()).not.toContain('Old 任务');

      tui.write(`${PREFIX}h`);
      const list = await tui.waitFor('已归档 (1)');
      expect(list).toContain('▸ Old 任务');
      expect(list).toContain('└ Old 子任务');
      tui.write('r');
      await tui.waitFor('没有归档的任务');
      expect((await getTask(w, old.id)).archivedAt).toBeNull();
      tui.write('q');
      // The window closes with the program; Home shows the task again.
      await tui.waitFor((s) => s.includes('Old 任务') && !s.includes('已归档 ('));

      await w.capJson`task archive ${old.id}`;
      await tui.waitFor((s) => !s.includes('Old 任务'));
      tui.write(`${PREFIX}h`);
      await tui.waitFor('▸ Old 任务');
      tui.write('D');
      const armed = await tui.waitFor('再按一次 D 彻底删除');
      expect(armed).toContain('会删掉 2 个任务');
      expect((await getTask(w, old.id)).archivedAt).not.toBeNull();
      tui.write('D');
      await tui.waitFor('没有归档的任务');
      const gone = await w.capArgv(['task', 'get', old.id, '--json']);
      expect(gone.code).not.toBe(0);
      expect((await getTask(w, keep.id)).archivedAt).toBeNull();
      tui.write('q');
      await detach(tui);
    });

    test('^b h from Home: Esc takes back a D, q goes back to Home, not to a task window', async () => {
      const w = await world();
      const { task: open } = await w.capJson<{ task: Task }>`task new ${'Open 任务'}`;
      const { task: old } = await w.capJson<{ task: Task }>`task new ${'Gone 任务'}`;
      await w.capJson`task archive ${old.id}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('Open 任务');
      await tui.waitFor('m 操作');
      // A task window (window 1), then back to Home (window 0).
      tui.write('\r');
      await tui.waitFor('1 任务');
      tui.write(`${PREFIX}0`);
      await tui.waitFor('m 操作');
      tui.write(`${PREFIX}h`);
      await tui.waitFor('▸ Gone 任务');
      tui.write('D');
      await tui.waitFor('再按一次 D 彻底删除');
      tui.write('\x1b');
      // Esc disarms; the list stays open (#264).
      await tui.waitFor((s) => s.includes('▸ Gone 任务') && !s.includes('再按一次'));
      expect((await getTask(w, old.id)).archivedAt).not.toBeNull();
      tui.write('q');
      await tui.waitFor((s) => s.includes('m 操作') && !s.includes('已归档 ('));
      expect(tui.screen()).not.toContain('1 任务');
      expect(open.id).toBeTruthy();
      await detach(tui);
    });

    test('^b c makes a one-step draft and opens it: nothing runs until approved', async () => {
      const w = await world();
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('还没有任务');
      tui.write(`${PREFIX}c`);
      await tui.waitFor('新主任务');
      // Each answer is typed, seen, then confirmed: on a loaded CI runner a line and its ⏎ sent in
      // one write once left the title in the field with the ⏎ gone.
      const answer = async (text: string) => {
        tui.write(text);
        await tui.waitFor(`> ${text}`);
        tui.write('\r');
      };
      // ← moves the cursor: a typo mid-title is fixed in place (#264).
      tui.write('Solo任务');
      await tui.waitFor('> Solo任务');
      tui.write('\x1b[D\x1b[D ');
      await tui.waitFor('> Solo 任务');
      tui.write('\r');
      // How it starts: 先做计划 is preselected (直接跑 is tui-v2/new-task-mode).
      await tui.waitFor('▸ 1 先做计划');
      tui.write('\r');
      // #248: approving needs a brief and acceptance criteria, so the form asks for them.
      await tui.waitFor('要做什么（brief');
      await answer('写一个脚本');
      await tui.waitFor('怎样算完成（验收标准');
      await answer('脚本能跑');
      // Its window opens on the page, the draft selected.
      await tui.waitFor('▸ 📝 Solo 任务');
      await tui.waitFor('1 任务');
      const solo = (await tree(w)).nodes.find((t) => t.title === 'Solo 任务');
      if (!solo) throw new Error('Solo 任务 was not created');
      expect(solo.phase).toBe('draft');
      const full = await getTask(w, solo.id);
      expect([full.brief, full.acceptance]).toEqual(['写一个脚本', '脚本能跑']);

      // The page says where a draft is approved: y here and t both point to the plan tab.
      tui.write('y');
      await tui.waitFor('草稿在 plan 页批准：按 2，再按 y 两次');
      tui.write('t');
      await tui.waitFor('草稿还没批准：按 2 到 plan 页，y 按两次批准');
      tui.write('m');
      const menu = await tui.waitFor('加子任务…');
      expect(menu).not.toContain('启动 run');
      expect(menu).not.toContain('验收（跑 verifier）');
      tui.write('q');
      expect(await runsOf(w, solo.id)).toHaveLength(0);
      await detach(tui);
    });

    test('a new ask and a finished task ring and send OSC 9; 🔵 until seen', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Notify 任务'}`;
      const { task: other } = await w.capJson<{ task: Task }>`task new ${'Other 任务'}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('Notify 任务');
      await tui.waitFor('m 操作');
      expect(tui.raw()).not.toContain('\x1b]9;');

      await w.capJson<{ run: Run }>`run start ${root.id}`;
      await until(() => (tui.raw().includes('\x1b]9;🙋 Notify 任务 等你') ? true : undefined));
      await until(async () => {
        const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open --route-to user`)
          .items;
        return asks.length > 0 ? asks : undefined;
      });

      // Finish the other task while the sidebar has the first one selected.
      await w.capJson`task set ${other.id} --intent done --expect-version ${(await getTask(w, other.id)).version}`;
      await until(() => (tui.raw().includes('\x1b]9;✅ Other 任务 完成') ? true : undefined));
      expect(tui.raw()).toContain('\x07');
      await tui.waitFor('🔵');
      // Selecting it counts as seeing it.
      tui.write('j');
      await tui.waitFor((s) => !s.includes('🔵'));
      await detach(tui);
    });
  },
);
