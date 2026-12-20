// A 🙋 row opens its ask on the 任务 tab, where the card is, even when its task's window was left
// on another tab (Luke 12/20: a click in 等你 showed 试验 instead). Only the Rust capi has the
// mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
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

const SIZE = { cols: 160, rows: 44 };

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 100));
  }
}

async function openAsks(w: World): Promise<Ask[]> {
  return (await w.capJson<{ items: Ask[] }>`ask list --state open --route-to user`).items;
}

/** A left click (SGR 1006) on the first cell of `text`, which must be on screen. */
async function press(p: PtyCapi, text: string): Promise<void> {
  await p.waitFor(text);
  const { x, y } = p.at(text);
  const at = `${String(x + 1)};${String(y + 1)}`;
  p.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 needs you: opening an ask',
  { timeout: 120_000 },
  () => {
    test('a 🙋 row opens the 任务 tab on the card, not the tab the window was left on', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      servers.push(`${w.home}/mux/sock`);
      const { task } = await w.capJson<{ task: Task }>`task new ${'修登录重试'}`;
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('修登录重试');

      // Leave the task's window on 试验.
      tui.write('\r');
      await tui.waitFor('🌳1 任务');
      await tui.waitFor((s) => /^ 树/m.test(s));
      tui.write('5');
      // The tab's heading, not its body: a TS daemon refuses trial.* (blackbox-rust-cli).
      await tui.waitFor('试验 · 修登录重试');
      await press(tui, '🏠主页');
      await tui.waitFor((s) => s.includes('[🆕 新任务 n]') && !s.includes('🌳1 任务'));

      // The ask is on the main task itself: the case that kept the old tab.
      await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until(async () => (await openAsks(w))[0]);
      await press(tui, '修登录重试：');
      const page = await tui.waitFor(
        (s) => s.includes('等你 · 这棵树 1/1') && s.includes('y 允许'),
      );
      expect(page).not.toContain('试验 · 修登录重试');
      tui.write('\x02d');
      expect(await tui.exited).toBe(0);
    });
  },
);
