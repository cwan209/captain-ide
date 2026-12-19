// `capi tui` (v2, V2-RUST §4): the mux with Captain's panes in it, in a real pty against a real
// daemon. The mux server outlives the client: detaching and starting `capi tui` again comes back to
// the same windows. Only the Rust capi has it, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';
import { stopMuxServer } from '../../mux.ts';
import type { Task } from '@captain/protocol';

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

const ENTER = '\r';
const PREFIX = '\x02';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 mux session',
  { timeout: 90_000 },
  () => {
    test('sidebar and Captain side by side, a window per task, detach and come back', async () => {
      const w = await world({});
      servers.push(`${w.home}/mux/sock`);
      await w.capJson`task new ${'上线个人博客'}`;

      const tui = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      await tui.waitFor('上线个人博客');
      // The sidebar keeps its fixed width; Captain's pane fills the rest.
      expect(tui.at('上线个人博客').x).toBeLessThan(32);
      const bar = await tui.waitFor('^b d detach');
      // Captain's own prefix keys are in the bar under their names (#264).
      expect(bar).toContain('^b c 新主任务');
      expect(bar).toContain('^b h 已归档');
      // The sidebar has focus; ^b % splits Captain's pane instead, so the sidebar keeps its width.
      tui.write(`${PREFIX}%`);
      await new Promise((r) => setTimeout(r, 500));
      expect(tui.at('上线个人博客').x).toBeLessThan(32);
      expect(tui.screen()).toContain('m 操作');
      tui.write('exit\r');
      await new Promise((r) => setTimeout(r, 500));
      // Typing right after the focus change got lost; give the mux a moment.
      tui.write(`${PREFIX}\x1b[D`);
      await new Promise((r) => setTimeout(r, 1000));

      // ⏎ on a task opens its own window: the task page (tabs, tree) left of the agent terminal.
      tui.write(ENTER);
      await tui.waitFor('现在没有 agent 在跑');
      await tui.waitFor('1 任务');
      // The page is connected and loaded: its tree shows the task, selected.
      await tui.waitFor('▸ ⚪ 上线个人博客');
      expect(tui.screen()).not.toContain(' 主任务 ');
      // The agent's terminal opens under the page, full width.
      expect(tui.at('1 任务').y).toBeLessThan(tui.at('现在没有 agent 在跑').y);

      // ^b 0 goes back home.
      tui.write(`${PREFIX}0`);
      await tui.waitFor('m 操作');

      // ^b d detaches; the panes keep running in the server.
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
      expect(tui.raw()).toContain('[capi tui: detached]');

      const again = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      await again.waitFor('上线个人博客');
      again.write(`${PREFIX}1`);
      await again.waitFor('现在没有 agent 在跑');
      again.write(`${PREFIX}d`);
      expect(await again.exited).toBe(0);

      // The mux server dies (reboot, crash): the next capi tui restores the windows and puts the
      // panels back in them, not bare shells.
      stopMuxServer(`${w.home}/mux/sock`);
      await new Promise((r) => setTimeout(r, 300));
      const restored = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      await restored.waitFor('上线个人博客');
      restored.write(`${PREFIX}1`);
      await restored.waitFor('现在没有 agent 在跑');
      await restored.waitFor('1 任务');
      restored.write(`${PREFIX}d`);
      expect(await restored.exited).toBe(0);
    });

    test('a double click on a sidebar task opens it, like ⏎', async () => {
      const w = await world({});
      servers.push(`${w.home}/mux/sock`);
      await w.capJson`task new ${'上线个人博客'}`;
      const tui = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      await tui.waitFor('上线个人博客');
      const at = tui.at('上线个人博客');
      const pos = `${String(at.x + 1)};${String(at.y + 1)}`;
      // Both clicks in one write, as a fast double click arrives.
      tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m`.repeat(2));
      await tui.waitFor('1 任务');
      await tui.waitFor('▸ ⚪ 上线个人博客');
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('starts with the task list focused and names the focused pane in the bar', async () => {
      const w = await world({});
      servers.push(`${w.home}/mux/sock`);
      await w.capJson`task new ${'整理照片'}`;

      const tui = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      // The keys are in the task list, and the bar says so (Luke 12/19: they went to Claude).
      await tui.waitFor('任务列表 · ^b → Captain');
      await tui.waitFor('^b → Captain（跟它说话）');
      tui.write(`${PREFIX}\x1b[C`);
      await tui.waitFor('Captain · ^b ← 任务列表');
      // Left in Captain's pane, the layout is saved (every 2 s) and the server dies.
      await new Promise((r) => setTimeout(r, 2500));
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
      stopMuxServer(`${w.home}/mux/sock`);
      await new Promise((r) => setTimeout(r, 300));

      // A new capi tui starts in the task list again: ⏎ opens the task, not a line to Claude.
      const again = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      await again.waitFor('任务列表 · ^b → Captain');
      await again.waitFor('整理照片');
      again.write(ENTER);
      await again.waitFor('现在没有 agent 在跑');
      await again.waitFor('任务页 · ^b ↓ agent');
      again.write(`${PREFIX}d`);
      expect(await again.exited).toBe(0);
    });

    test('a task deleted or archived elsewhere closes its window and goes home', async () => {
      const w = await world({});
      servers.push(`${w.home}/mux/sock`);
      const { task: gone } = await w.capJson<{ task: Task }>`task new ${'要删的任务'}`;
      const tui = ptyCapi(w, ['tui'], { cols: 120, rows: 30 });
      const open = async (title: string): Promise<void> => {
        // One task at a time, so it is the one selected.
        await tui.waitFor((s) => s.includes('任务列表 · ^b → Captain') && s.includes(title));
        tui.write(ENTER);
        await tui.waitFor((s) => s.includes(`1:${title}`) && s.includes('现在没有 agent 在跑'));
      };

      await open('要删的任务');
      // Luke 12/19: windows of deleted tasks stayed, each saying 找不到任务.
      await w.capJson`task delete ${gone.id} --force --yes`;
      const home = await tui.waitFor((s) => !s.includes('1:要删的任务') && s.includes('m 操作'));
      expect(home).not.toContain('找不到任务');

      const { task: kept } = await w.capJson<{ task: Task }>`task new ${'要归档的任务'}`;
      await open('要归档的任务');
      await w.capJson`task archive ${kept.id} --force`;
      await tui.waitFor((s) => !s.includes('1:要归档的任务') && s.includes('m 操作'));
      // The client stays attached the whole time.
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('refuses to nest inside its own pane', async () => {
      const w = await world({});
      const r = await w.capArgv(['tui'], { CAPTAIN_MUX_SOCKET: '/tmp/x' });
      expect(r.code).not.toBe(0);
      expect(r.stderr).toContain('already inside capi tui');
    });
  },
);
