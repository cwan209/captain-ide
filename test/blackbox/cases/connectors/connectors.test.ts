// Connectors (§15) from outside: what the CLI and the loopback web port show. The sign-in itself
// (discovery, PKCE, refresh) and the proxy's token swap need a fake HTTPS MCP server and a live
// run, so the daemon's unit tests cover them; here we pin the parts a person or agent sees:
// - tokens never land in connectors.json (#81);
// - --roles may be left out: the Captain alone gets the tools (#249);
// - tools are not pre-approved unless listed (#81, Mac mini: all 27 Atlassian tools were);
// - without a web port, login says why instead of failing later (#81);
// - a pasted address that isn't the callback is refused with what to paste (#81);
// - a callback with an unknown state answers the browser, and the MCP proxy refuses callers with
//   no run token or from a browser page (#81, #94 kept the proxy from crashing the daemon).
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { freePort } from '../../ports.ts';

afterEach(closeAllWorlds);

interface Connector {
  name: string;
  url: string;
  roles: string[];
  autoApprove: string[];
  state: string;
  expiresAt: string | null;
  lastError: string | null;
}

describe.skipIf(!realDaemonAvailable())('connectors', () => {
  test('add, list, set and remove; login needs the web port', async () => {
    const w = await world({ env: { CAPTAIN_WEB_PORT: 'off' } });
    const { connector } = await w.capJson<{ connector: Connector }>`
      connector add atl https://mcp.atlassian.com/v1/sse --roles captain`;
    expect(connector).toEqual({
      name: 'atl',
      url: 'https://mcp.atlassian.com/v1/sse',
      roles: ['captain'],
      autoApprove: [],
      state: 'needs_login',
      expiresAt: null,
      lastError: null,
    });
    // Same name again: a conflict, not a second entry.
    expect(
      (await w.cap`connector add atl https://mcp.atlassian.com/v1/sse --roles captain`).code,
    ).toBe(4);
    // Only https servers.
    expect((await w.cap`connector add plain http://mcp.example.com/mcp --roles captain`).code).toBe(
      7,
    );

    const set = await w.capJson<{ connector: Connector }>`
      connector set atl --auto-approve search --roles captain,leader`;
    expect(set.connector).toMatchObject({ autoApprove: ['search'], roles: ['captain', 'leader'] });
    const { items } = await w.capJson<{ items: Connector[] }>`connector list`;
    expect(items.map((c) => c.name)).toEqual(['atl']);

    const login = await w.cap`connector login atl`;
    expect(login.code).toBe(6);
    expect(login.stdout + login.stderr).toContain('web port');

    const pasted = await w.cap`connector complete ${'http://127.0.0.1:1/elsewhere?code=x'}`;
    expect(pasted.code).toBe(7);
    expect(pasted.stdout + pasted.stderr).toContain('/oauth/callback');

    // Destructive: needs --yes.
    expect((await w.cap`connector remove atl`).code).toBe(9);
    expect(await w.capJson`connector remove atl --yes`).toEqual({ removed: true });
    expect(await w.capJson`connector list`).toEqual({ items: [] });
  });

  test('add without --roles offers the connector to the Quoll only (#249)', async () => {
    // The help's own example has no --roles; the Rust daemon refused it with "missing field roles".
    const w = await world({ env: { CAPTAIN_WEB_PORT: 'off' } });
    const { connector } = await w.capJson<{ connector: Connector }>`
      connector add atlassian https://mcp.atlassian.com/v2/mcp`;
    expect(connector.roles).toEqual(['captain']);
  });

  test('web port: an unknown sign-in return and callers without a run token are refused', async () => {
    const port = String(await freePort());
    const w = await world({ env: { CAPTAIN_WEB_PORT: port } });
    await w.capJson`connector add atl https://mcp.atlassian.com/v1/sse --roles captain`;
    const origin = `http://127.0.0.1:${port}`;

    const cb = await fetch(`${origin}/oauth/callback?state=nope&code=x`);
    expect(cb.status).toBe(400);
    expect(await cb.text()).toContain('unknown');

    const anon = await fetch(`${origin}/mcp/atl`, { method: 'POST', body: '{}' });
    expect(anon.status).toBe(401);
    const forged = await fetch(`${origin}/mcp/atl`, {
      method: 'POST',
      headers: { Authorization: 'Bearer not-a-run' },
      body: '{}',
    });
    expect(forged.status).toBe(401);
    const fromPage = await fetch(`${origin}/mcp/atl`, {
      method: 'POST',
      headers: { Authorization: 'Bearer not-a-run', Origin: 'http://evil.example' },
      body: '{}',
    });
    expect(fromPage.status).toBe(403);

    // The daemon is still there, and no token was written anywhere.
    expect((await w.cap`whoami`).code).toBe(0);
    const { items } = await w.capJson<{ items: Connector[] }>`connector list`;
    expect(items[0]?.state).toBe('needs_login');
  });
});
