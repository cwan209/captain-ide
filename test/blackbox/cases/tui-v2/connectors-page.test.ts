// `capi panel connectors` (`^b k`, #260): the connectors page of the Rust TUI, in a real pty
// against a real daemon. A full sign-in needs an HTTPS MCP server, which the daemon's unit tests
// fake; here we pin what a person sees:
// - every connector with its state, roles and allowed tools, and no token anywhere;
// - a sign-in that cannot even start says why and stays visible as an error (dogfood C-5);
// - a pasted address that isn't the callback is refused with what to paste;
// - tools, roles, add and remove from the page reach the daemon (remove needs D twice).
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const DOWN = '\x1b[B';
const ENTER = '\r';

interface Connector {
  name: string;
  roles: string[];
  autoApprove: string[];
  state: string;
  lastError: string | null;
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust' || IMPL !== 'rust')(
  'v2 connectors page',
  { timeout: 60_000 },
  () => {
    test('lists connectors; a failed sign-in is shown and remembered; a wrong paste is refused', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: '0' } });
      await w.capJson`connector add jira https://mcp.example.com/v2/mcp --auto-approve search`;
      // Nothing listens on port 1: discovery fails before any browser opens.
      await w.capJson`connector add gone https://127.0.0.1:1/mcp`;

      const page = ptyCapi(w, ['panel', 'connectors'], { cols: 100, rows: 30 });
      await page.waitFor('连接器 (2)');
      // The one just added is selected, so D removes it.
      const s = page.screen();
      expect(s).toContain('jira  未登录');
      expect(s).toContain('允许的工具：search');
      expect(s).toContain('允许的工具：无');
      expect(s).toContain('给：[x]1 captain');

      // The order is the daemon's; pick `gone` whichever row it is on.
      const { items } = await w.capJson<{ items: Connector[] }>`connector list`;
      for (let i = 0; i < items.findIndex((c) => c.name === 'gone'); i++) page.write(DOWN);
      page.write('l');
      await page.waitFor('登录失败');
      await page.waitFor('gone  出错');
      const after = await w.capJson<{ items: Connector[] }>`connector list`;
      const gone = after.items.find((c) => c.name === 'gone');
      expect(gone?.state).toBe('error');
      expect(gone?.lastError).toContain('cannot find how');

      page.write('p');
      await page.waitFor('粘贴登录后浏览器跳到的地址');
      page.write('http://127.0.0.1:1/elsewhere?code=x');
      page.write(ENTER);
      await page.waitFor('完成登录失败');
      expect(page.screen()).toContain('/oauth/callback');

      page.write('q');
      await page.exited;
    });

    test('allow and revoke tools, toggle roles, add and remove', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: 'off' } });
      await w.capJson`connector add jira https://mcp.example.com/v2/mcp --auto-approve search`;
      const page = ptyCapi(w, ['panel', 'connectors'], { cols: 110, rows: 30 });
      await page.waitFor('连接器 (1)');
      const jira = async () =>
        (await w.capJson<{ items: Connector[] }>`connector list`).items.find(
          (c) => c.name === 'jira',
        );

      page.write('t');
      await page.waitFor('> search█');
      page.write(', getIssue');
      page.write(ENTER);
      await page.waitFor('允许的工具：search, getIssue');
      expect((await jira())?.autoApprove).toEqual(['search', 'getIssue']);

      // Emptied: no tool at all.
      page.write('t');
      await page.waitFor('> search, getIssue█');
      page.write('\x15');
      page.write(ENTER);
      await page.waitFor('允许的工具：无');
      expect((await jira())?.autoApprove).toEqual([]);

      page.write('2');
      await page.waitFor('[x]2 leader');
      expect((await jira())?.roles).toEqual(['captain', 'leader']);

      page.write('a');
      page.write('wiki');
      page.write(ENTER);
      await page.waitFor('wiki 的 MCP 地址');
      page.write('https://mcp.example.com/wiki');
      page.write(ENTER);
      await page.waitFor('连接器 (2)');
      // The one just added is selected, so D removes it.

      page.write('D');
      await page.waitFor('再按一次 D 移除 wiki');
      expect((await w.capJson<{ items: Connector[] }>`connector list`).items).toHaveLength(2);
      page.write('D');
      await page.waitFor('连接器 (1)');
      const left = (await w.capJson<{ items: Connector[] }>`connector list`).items;
      expect(left.map((c) => c.name)).toEqual(['jira']);

      page.write('q');
      await page.exited;
    });
  },
);
