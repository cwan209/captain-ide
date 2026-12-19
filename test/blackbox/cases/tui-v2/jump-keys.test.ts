// Prefix keys that take the person somewhere else (TUI.md T3, TECH_DESIGN §9.5): `^b B` opens the
// browser version at the page they are on; `^b a` goes to the next thing waiting on them, from any
// window (TUI.md §4, V2-REVIEW G9). CAPTAIN_BROWSER stands in for the browser, so nothing
// real launches, on Linux or macOS. Only the Rust capi has the mux: runs with CAPTAIN_BLACKBOX_CLI=rust.
import { chmodSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';
import { focusedPaneTag, stopMuxServer } from '../../mux.ts';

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
const SIZE = { cols: 120, rows: 30 };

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

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 jump keys',
  { timeout: 90_000 },
  () => {
    test('^b B opens the browser version at home, and at the task in a task window', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: '0' } });
      servers.push(`${w.home}/mux/sock`);
      const { task } = await w.capJson<{ task: Task }>`task new ${'上线个人博客'}`;
      const opened = join(w.home, 'opened.txt');
      const browser = join(w.home, 'browser.sh');
      writeFileSync(browser, `#!/bin/sh\nprintf '%s\\n' "$1" >> '${opened}'\n`);
      chmodSync(browser, 0o755);
      const urls = (): string[] =>
        existsSync(opened) ? readFileSync(opened, 'utf8').trim().split('\n') : [];

      const tui = ptyCapi(w, ['tui'], SIZE, { CAPTAIN_BROWSER: browser });
      await tui.waitFor('m 操作');
      tui.write(`${PREFIX}B`);
      const home = await until(() => urls()[0]);
      expect(home).toMatch(/^http:\/\/127\.0\.0\.1:\d+\/auth\?code=[^#]+#\/$/);
      // The key's window closes by itself and the person is back where they pressed it.
      await tui.waitFor((s) => s.includes('m 操作') && !s.includes('已在浏览器打开'));

      tui.write('\r');
      await tui.waitFor('现在没有 agent 在跑');
      tui.write(`${PREFIX}B`);
      const page = await until(() => urls()[1]);
      expect(page).toMatch(new RegExp(`/auth\\?code=[^#]+#/task/${task.id}$`));
      await tui.waitFor((s) => s.includes('现在没有 agent 在跑') && !s.includes('已在浏览器打开'));
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test.skipIf(process.platform === 'darwin')(
      '^b B with no browser to hand it to shows the link until a key',
      async () => {
        const w = await world({ env: { CAPTAIN_WEB_PORT: '0' } });
        servers.push(`${w.home}/mux/sock`);
        const tui = ptyCapi(w, ['tui'], SIZE);
        await tui.waitFor('m 操作');
        tui.write(`${PREFIX}B`);
        const shown = await tui.waitFor('任意键关闭');
        expect(shown).toContain('在浏览器里打开这个链接');
        expect(shown).toMatch(/http:\/\/127\.0\.0\.1:\d+\/auth\?code=\S+#\//);
        tui.write('q');
        await tui.waitFor((s) => s.includes('m 操作') && !s.includes('任意键关闭'));
        tui.write(`${PREFIX}d`);
        expect(await tui.exited).toBe(0);
      },
    );

    test('^b a from any window opens the first ask in its tree, or says nothing is waiting', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const sock = `${w.home}/mux/sock`;
      servers.push(sock);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('m 操作');
      tui.write(`${PREFIX}a`);
      await tui.waitFor('没有等你的事');
      await tui.waitFor((s) => s.includes('m 操作') && !s.includes('没有等你的事'));

      const { task: root } = await w.capJson<{ task: Task }>`task new ${'修登录重试'}`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'复现 bug'} --parent ${root.id}`;
      await w.capJson<{ run: Run }>`run start ${child.id}`;
      await until(async () => (await openAsks(w))[0]);
      await tui.waitFor('🙋 等你 1');
      // Not from the sidebar: from the archive window, which knows nothing about asks.
      tui.write(`${PREFIX}h`);
      await tui.waitFor('没有归档');
      tui.write(`${PREFIX}a`);
      const page = await tui.waitFor(
        (s) => s.includes('等你 · 这棵树 1/1') && s.includes('y 允许'),
      );
      expect(page).toContain('复现 bug');
      expect(await focusedPaneTag(sock, `task:${root.id}`)).toBe(`page:${root.id}`);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
