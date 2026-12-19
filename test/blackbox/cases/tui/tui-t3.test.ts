// TUI T3 at the black-box layer (docs/proposals/TUI.md §9): mouse (SGR 1006), notifications and
// the tmux-style keys, through `capi tui` in a real pty against a real daemon.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** An SGR 1006 report at `text`: button 0 left, 2 right, 64 wheel up. */
function click(tui: PtyCapi, text: string, button = 0): void {
  const { x, y } = tui.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<${String(button)};${at}M`);
  if (button < 64) tui.write(`\x1b[<${String(button)};${at}m`);
}

async function getTask(w: World, id: string): Promise<Task> {
  return (await w.capJson<{ task: Task }>`task get ${id}`).task;
}

// The Rust capi has the v2 TUI instead: tui-v2/task-page.test.ts covers this there.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui T3',
  { timeout: 120_000 },
  () => {
    test('no tasks yet: the chat takes the width; restarts fold into one line without ids', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      // Two Captain starts/resumes leave system lines in the chat history.
      await w.capJson`captain send ${'hello'}`;
      await w.daemon.kill9();
      await w.daemon.start();
      await w.capJson`captain send ${'again'}`;
      const tui = ptyCapi(w, ['tui']);
      const s = await tui.waitFor('还没有任务');
      // Chat panel spans the full width: its top border reaches the last column.
      const top = s.split('\n').find((l) => l.includes('captain') && l.startsWith('╭'));
      expect(top?.endsWith('╮')).toBe(true);
      expect(top !== undefined && top.length > 100).toBe(true);
      expect(s).not.toMatch(/r_[0-9a-f]{8}/);
      expect(s).not.toContain('Links');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('arrow keys move the selection, in both cursor-key modes', async () => {
      const w = await world();
      await w.capJson`task new ${'Arrow A'}`;
      await w.capJson`task new ${'Arrow B'}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('▸ ⚪ Arrow A');
      // Normal mode (CSI) and application mode (SS3), as terminals send them.
      tui.write('\x1b[B');
      await tui.waitFor('▸ ⚪ Arrow B');
      tui.write('\x1bOA');
      await tui.waitFor('▸ ⚪ Arrow A');
      tui.write('\x1bOB');
      await tui.waitFor('▸ ⚪ Arrow B');
      tui.write('\x1b[A');
      await tui.waitFor('▸ ⚪ Arrow A');
      // Into the task page with enter, back with ^b 0.
      tui.write('\r');
      await tui.waitFor('home › ');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('no tasks: the arrows scroll the captain chat back and forth', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      for (let i = 1; i <= 8; i++) await w.capJson`captain send ${`msg ${String(i)}`}`;
      const tui = ptyCapi(w, ['tui'], { cols: 100, rows: 14 });
      await tui.waitFor('msg 8');
      tui.write('\x1b[A');
      await tui.waitFor('还有 1 行');
      tui.write('\x1bOA\x1bOA');
      await tui.waitFor('还有 3 行');
      tui.write('\x1b[B\x1b[B\x1b[B');
      await tui.waitFor((s) => !s.includes('还有') && s.includes('msg 8'));
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('chat input takes several lines (Ctrl+J, Alt+Enter) and Enter sends them', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('还没有任务');
      tui.write('c');
      tui.write('line one\nline two\x1b\rline three');
      await tui.waitFor((s) => s.includes('> line one') && s.includes('  line three'));
      tui.write('\r');
      const history = await until(async () => {
        const h = await w.capJson<{ items: { kind: string; body: string }[] }>`captain history`;
        return h.items.find((m) => m.kind === 'user_text') ? h.items : undefined;
      });
      expect(history.find((m) => m.kind === 'user_text')?.body).toContain(
        'line one\nline two\nline three',
      );
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('^b h: archived tasks with their tree; r restores, D twice deletes for good', async () => {
      const w = await world();
      const { task: keep } = await w.capJson<{ task: Task }>`task new ${'Keep 任务'}`;
      const { task: old } = await w.capJson<{ task: Task }>`task new ${'Old 任务'}`;
      await w.capJson`task new ${'Old 子任务'} --parent ${old.id}`;
      await w.capJson`task archive ${old.id}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Keep 任务');
      expect(tui.screen()).not.toContain('Old 任务');

      tui.write(`${CTRL_B}h`);
      const list = await tui.waitFor('已归档 (1)');
      expect(list).toContain('▸ Old 任务');
      expect(list).toContain('└ Old 子任务');
      tui.write('r');
      await tui.waitFor('没有归档的任务');
      expect((await getTask(w, old.id)).archivedAt).toBeNull();
      tui.write('q');
      await tui.waitFor('Old 任务');

      await w.capJson`task archive ${old.id}`;
      await tui.waitFor((s) => !s.includes('Old 任务'));
      tui.write(`${CTRL_B}h`);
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
      tui.write(`q${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('mouse: click selects, double-click opens, right-click menu, click home', async () => {
      const w = await world();
      await w.capJson`task new ${'Alpha 任务'}`;
      const { task: beta } = await w.capJson<{ task: Task }>`task new ${'Beta 任务'}`;
      await w.capJson`task new ${'Beta 子任务'} --parent ${beta.id}`;

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Beta 任务');
      // The TUI asks the terminal for SGR mouse reports.
      expect(tui.raw()).toContain('\x1b[?1006h');

      click(tui, 'Beta 任务');
      await tui.waitFor('Beta 任务 的树');
      await tui.waitFor('Beta 子任务');
      click(tui, 'Beta 任务');
      click(tui, 'Beta 任务');
      await tui.waitFor('home › ');

      click(tui, 'Beta 子任务', 2);
      // The status line also says "发消息（经 captain）", so wait for an item only the menu has.
      const menu = await tui.waitFor('在浏览器打开');
      expect(menu).not.toContain('拒绝');
      expect(menu).not.toContain('打开任务页');
      tui.write('\x1b');
      await tui.waitFor((s) => !s.includes('在浏览器打开'));

      click(tui, 'home');
      await tui.waitFor('主任务');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
      expect(tui.raw()).toContain('\x1b[?1006l');
    });

    test('notifications: a new ask and a finished task ring and send OSC 9; 🔵 until seen', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Notify 任务'}`;
      const { task: other } = await w.capJson<{ task: Task }>`task new ${'Other 任务'}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Notify 任务');
      expect(tui.raw()).not.toContain('\x1b]9;');

      await w.capJson<{ run: Run }>`run start ${root.id}`;
      await until(() => (tui.raw().includes('\x1b]9;🙋 Notify 任务 等你') ? true : undefined));
      await until(async () => {
        const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open --route-to user`)
          .items;
        return asks.length > 0 ? asks : undefined;
      });

      // Finish the other task while Home has the first one selected.
      await w.capJson`task set ${other.id} --intent done --expect-version ${(await getTask(w, other.id)).version}`;
      await until(() => (tui.raw().includes('\x1b]9;✅ Other 任务 完成\x07') ? true : undefined));
      expect(tui.raw()).toContain('\x07\x1b]9;✅ Other 任务 完成');
      await tui.waitFor('🔵');
      // Selecting it on Home counts as seeing it.
      tui.write('j');
      await tui.waitFor((s) => !s.includes('🔵'));
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('^b c makes a one-step draft: no run until y y approves it', async () => {
      const w = await world();
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('还没有任务');
      tui.write(`${CTRL_B}c`);
      await tui.waitFor('新主任务');
      tui.write('Solo 任务\r');
      await tui.waitFor('▸ 📝 Solo 任务');
      const solo = (await w.capJson<{ nodes: Task[] }>`task tree`).nodes.find(
        (t) => t.title === 'Solo 任务',
      );
      if (!solo) throw new Error('Solo 任务 was not created');
      expect(solo.phase).toBe('draft');

      tui.write('\r');
      await tui.waitFor('home ›');
      tui.write('t');
      await tui.waitFor('草稿还没批准，先按 y 批准');
      tui.write('m');
      const menu = await tui.waitFor('加子任务…');
      expect(menu).not.toContain('启动 run');
      expect(menu).not.toContain('验收（跑 verifier）');
      tui.write('q');

      // A leaf needs a brief and acceptance before approval, as Captain's leaves do.
      tui.write('y');
      await tui.waitFor('再按一次 y');
      tui.write('y');
      await tui.waitFor('批准被拒');
      await w.capJson`task set ${solo.id} --brief ${'Say hi'} --acceptance ${'It said hi'} --expect-version ${(await getTask(w, solo.id)).version}`;
      // y approves at the version the TUI has: wait for the edit to reach it.
      await tui.waitFor('Say hi');
      tui.write('y');
      await tui.waitFor('再按一次 y');
      tui.write('y');
      await tui.waitFor('已批准');
      await until(async () =>
        (await getTask(w, solo.id)).phase === 'approved' ? true : undefined,
      );
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('^b c creates, ^b , renames, ^b & twice archives, ^b : runs capi', async () => {
      const w = await world();
      await w.capJson`task new ${'Seed 任务'}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Seed 任务');

      tui.write(`${CTRL_B}c`);
      await tui.waitFor('新主任务');
      tui.write('Gamma 任务\r');
      await tui.waitFor('▸ 📝 Gamma 任务');
      const tree = await w.capJson<{ nodes: Task[] }>`task tree`;
      const gamma = tree.nodes.find((t) => t.title === 'Gamma 任务');
      expect(gamma).toBeDefined();
      if (!gamma) return;
      // A new task is a draft: it goes through plan review before anything runs.
      expect(gamma.phase).toBe('draft');

      tui.write(`${CTRL_B},`);
      await tui.waitFor('改名');
      tui.write('\x15Delta 任务\r');
      await tui.waitFor('▸ 📝 Delta 任务');
      expect((await getTask(w, gamma.id)).title).toBe('Delta 任务');

      tui.write(`${CTRL_B}&`);
      await tui.waitFor('再按一次 ^b &');
      expect((await getTask(w, gamma.id)).archivedAt).toBeNull();
      tui.write(`${CTRL_B}&`);
      await tui.waitFor('已归档');
      await until(async () =>
        (await getTask(w, gamma.id)).archivedAt !== null ? true : undefined,
      );
      await tui.waitFor((s) => !s.includes('Delta 任务'));

      tui.write(`${CTRL_B}:`);
      tui.write('task tree\r');
      const out = await tui.waitFor('exit 0');
      expect(out).toContain('Seed 任务');
      tui.write('x');
      await tui.waitFor((s) => !s.includes('exit 0'));

      // Longer than the screen: starts at the top, scrolls to the end, q closes.
      tui.write(`${CTRL_B}:`);
      tui.write('--help\r');
      const help = await tui.waitFor('drive Captain from the command line');
      expect(help).toMatch(/1–\d+\/\d+/);
      tui.write('G');
      await tui.waitFor((s) => !s.includes('drive Captain from the command line'));
      tui.write('q');
      await tui.waitFor((s) => !/1–\d+\/\d+|\d+–\d+\/\d+ ·/.test(s));

      tui.write(`${CTRL_B}:`);
      tui.write('run attach r_x\r');
      await tui.waitFor('要在 TUI 外面跑');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
