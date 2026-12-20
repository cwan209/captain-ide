// Getting around the v2 TUI by mouse (Luke 12/19: too much was key-only): the sidebar's 🆕 and 📂
// buttons, the task page's 🤖 to the agent pane and a click back on the page, and 🏠 home.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';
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
const ESC = '\x1b';
const SIZE = { cols: 200, rows: 50 };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const atHome = (s: string) => s.includes('[🆕 新任务 n]') && !s.includes('🌳1 任务');

/** Sends `key` until Home shows: under CI load the first press can reach a pane still starting. */
async function goHome(p: PtyCapi, key: string): Promise<void> {
  const end = Date.now() + 20_000;
  for (;;) {
    p.write(key);
    try {
      await p.waitFor(atHome, 3_000);
      return;
    } catch (e) {
      if (Date.now() > end) throw e;
      // A retry means the key was lost: say so in the CI log, with the screen it hit.
      process.stderr.write(
        `goHome: ${JSON.stringify(key)} did not reach Home; retrying. Screen:\n${p.screen()}\n`,
      );
    }
  }
}

/** A left click (SGR 1006) on the first cell of `text`, which must be on screen. */
async function press(p: PtyCapi, text: string): Promise<void> {
  await p.waitFor(text);
  const { x, y } = p.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  p.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 buttons: sidebar and moving around',
  { timeout: 120_000 },
  () => {
    test('🆕 opens the new task form; 📂 opens a task; 🤖 and a click move between page and agent; 🏠 goes home', async () => {
      const w = await world();
      await w.capJson<{ task: Task }>`task new ${'按钮导航'}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('按钮导航');

      await press(tui, '[🆕 新任务 n]');
      await tui.waitFor((s) => s.includes('┌ 新主任务') && s.includes('Esc 取消'));
      // Esc leaves the form; its window closes.
      tui.write(ESC);
      await tui.waitFor((s) => !s.includes('┌ 新主任务') && s.includes('[📂 打开 ⏎]'));

      await press(tui, '[📂 打开 ⏎]');
      await tui.waitFor('🌳1 任务');
      await tui.waitFor((s) => s.includes('▸') && /^ 树/m.test(s));

      await press(tui, '[🤖 agent ⏎]');
      // The keyboard is in the agent pane: `z` means nothing to the page, so type it until the
      // agent pane echoes it (the focus moves through the mux).
      const typed = (s: string) => /^> *z+ *$/m.test(s);
      const end = Date.now() + 15_000;
      while (!typed(tui.screen())) {
        if (Date.now() > end)
          throw new Error(`keys never reached the agent pane:\n${tui.screen()}`);
        tui.write('z');
        await sleep(300);
      }
      // A click on the page's tree title takes the keyboard back: m opens the page's menu.
      await press(tui, ' 树');
      await sleep(300);
      tui.write('m');
      await tui.waitFor('换模型重跑…');
      tui.write(ESC);
      await tui.waitFor((s) => !s.includes('换模型重跑…'));

      await press(tui, '🏠主页');
      await tui.waitFor((s) => s.includes('[🆕 新任务 n]') && !s.includes('🌳1 任务'));
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('right click on a home row opens its actions; Esc and ⌥H (each spelling) go home', async () => {
      const w = await world();
      await w.capJson<{ task: Task }>`task new ${'第一件'}`;
      await w.capJson<{ task: Task }>`task new ${'右键这件'}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('右键这件');
      const { x, y } = tui.at('右键这件');
      const at = `${String(x + 1)};${String(y + 1)}`;
      tui.write(`\x1b[<2;${at}M\x1b[<2;${at}m`);
      await tui.waitFor('标记完成');
      // The menu is the right-clicked row's: ⏎ on its first item opens that task.
      tui.write(ESC);
      await tui.waitFor((s) => !s.includes('标记完成'));
      tui.write('\r');
      await tui.waitFor((s) => s.includes('🌳1 任务') && s.includes('右键这件'));
      await tui.waitFor((s) => s.includes('Esc 主页') && /^ 树/m.test(s));
      await goHome(tui, ESC);

      // From the agent pane, ⌥H: ESC h (Option as Meta) or ˙ (Option not Meta, macOS default).
      for (const alt of ['\x1bh', '˙']) {
        tui.write('\r');
        await press(tui, '[🤖 agent ⏎]');
        await tui.waitFor('⌥H 主页');
        await goHome(tui, alt);
      }
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
