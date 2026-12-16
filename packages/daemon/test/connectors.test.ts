import { mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { createServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Role } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { ConnectorsService } from '../src/domains/connectors/service.ts';
import type { Fetch } from '../src/domains/connectors/oauth.ts';
import { quietLog } from './helpers.ts';

const MCP = 'https://mcp.example.com/v2/mcp';
const AS = 'https://auth.example.com';

/** A fake MCP server and authorization server, behind one fetch. */
function fakeRemote() {
  const calls: { url: string; init?: RequestInit }[] = [];
  let issued = 0;
  let validToken = '';
  const tokens = () => {
    issued += 1;
    validToken = `at-${String(issued)}`;
    return Response.json({
      access_token: validToken,
      token_type: 'Bearer',
      expires_in: 3600,
      refresh_token: `rt-${String(issued)}`,
    });
  };
  const fetch: Fetch = (url, init) => {
    calls.push({ url, ...(init === undefined ? {} : { init }) });
    const auth = new Headers(init?.headers).get('authorization');
    if (url === MCP) {
      if (auth !== `Bearer ${validToken}` || validToken === '') {
        return Promise.resolve(
          new Response('', {
            status: 401,
            headers: {
              'WWW-Authenticate': `Bearer resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource/v2/mcp"`,
            },
          }),
        );
      }
      return Promise.resolve(
        new Response('{"jsonrpc":"2.0","id":1,"result":{}}', {
          headers: { 'Content-Type': 'application/json', 'Mcp-Session-Id': 'sess-1' },
        }),
      );
    }
    if (url === 'https://mcp.example.com/.well-known/oauth-protected-resource/v2/mcp') {
      return Promise.resolve(Response.json({ authorization_servers: [AS] }));
    }
    if (url === `${AS}/.well-known/oauth-authorization-server`) {
      return Promise.resolve(
        Response.json({
          issuer: AS,
          authorization_endpoint: `${AS}/authorize`,
          token_endpoint: `${AS}/token`,
          registration_endpoint: `${AS}/register`,
        }),
      );
    }
    if (url === `${AS}/register`) return Promise.resolve(Response.json({ client_id: 'cid-1' }));
    if (url === `${AS}/token`) return Promise.resolve(tokens());
    return Promise.resolve(new Response('', { status: 404 }));
  };
  return {
    fetch,
    calls,
    revoke: () => {
      validToken = 'revoked';
    },
  };
}

const servers: Server[] = [];
afterEach(() => {
  for (const s of servers.splice(0)) s.close();
});

function setup(roles: Record<string, Role> = { 'tok-captain': 'captain', 'tok-worker': 'worker' }) {
  const home = mkdtempSync(join(tmpdir(), 'cpt-conn-'));
  const remote = fakeRemote();
  let now = 1_000_000;
  let port: number | null = 4321;
  const svc = new ConnectorsService({
    home,
    log: quietLog,
    port: () => port,
    runRole: (t) => roles[t] ?? null,
    fetch: remote.fetch,
    nowMs: () => now,
  });
  return {
    home,
    remote,
    svc,
    tick: (ms: number) => {
      now += ms;
    },
    setPort: (p: number) => {
      port = p;
    },
  };
}

async function signIn(t: ReturnType<typeof setup>) {
  t.svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
  const { authorizeUrl } = await t.svc.login('atl');
  const u = new URL(authorizeUrl);
  const state = u.searchParams.get('state') ?? '';
  return { u, cb: await t.svc.callback(new URLSearchParams({ state, code: 'the-code' })) };
}

async function proxyServer(svc: ConnectorsService): Promise<number> {
  const server = createServer((req, res) => {
    void svc.proxy('atl', req, res);
  });
  servers.push(server);
  await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
  return (server.address() as AddressInfo).port;
}

describe('connectors', () => {
  test('sign-in: discovery from the 401, dynamic registration, PKCE, state, resource', async () => {
    const t = setup();
    const { u, cb } = await signIn(t);
    expect(u.origin + u.pathname).toBe(`${AS}/authorize`);
    expect(u.searchParams.get('client_id')).toBe('cid-1');
    expect(u.searchParams.get('code_challenge_method')).toBe('S256');
    expect(u.searchParams.get('redirect_uri')).toBe('http://127.0.0.1:4321/oauth/callback');
    expect(u.searchParams.get('resource')).toBe(MCP);
    expect(cb.status).toBe(200);
    expect(t.svc.list()[0]).toMatchObject({ name: 'atl', state: 'connected', lastError: null });
    const tokenCall = t.remote.calls.find((c) => c.url === `${AS}/token`);
    const form = new URLSearchParams(bodyText(tokenCall?.init?.body));
    expect(form.get('grant_type')).toBe('authorization_code');
    expect(form.get('code_verifier')?.length).toBeGreaterThan(40);
    // Tokens sit in a 0600 file under secrets/, never in connectors.json.
    const secret = join(t.home, 'secrets', 'connectors', 'atl.json');
    expect(statSync(secret).mode & 0o777).toBe(0o600);
    expect(readFileSync(join(t.home, 'connectors.json'), 'utf8')).not.toContain('at-1');
  });

  test('a callback with an unknown state, or used twice, is refused', async () => {
    const t = setup();
    t.svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
    expect((await t.svc.callback(new URLSearchParams({ state: 'x', code: 'c' }))).status).toBe(400);
    const state = new URL((await t.svc.login('atl')).authorizeUrl).searchParams.get('state') ?? '';
    expect((await t.svc.callback(new URLSearchParams({ state, code: 'c' }))).status).toBe(200);
    expect((await t.svc.callback(new URLSearchParams({ state, code: 'c' }))).status).toBe(400);
  });

  test('a sign-in finished on another device: the pasted address completes it', async () => {
    const t = setup();
    t.svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
    const state = new URL((await t.svc.login('atl')).authorizeUrl).searchParams.get('state') ?? '';
    await expect(t.svc.complete('http://127.0.0.1:4321/elsewhere?code=c')).rejects.toThrow(
      /oauth\/callback/,
    );
    const landed = `http://127.0.0.1:4321/oauth/callback?code=the-code&state=${state}`;
    expect(await t.svc.complete(landed)).toMatchObject({ name: 'atl', state: 'connected' });
    // Pasted again, or after the browser already reached the daemon: already signed in.
    expect(await t.svc.complete(landed)).toMatchObject({ name: 'atl', state: 'connected' });
    await expect(
      t.svc.complete('http://127.0.0.1:4321/oauth/callback?code=c&state=nope'),
    ).rejects.toThrow(/unknown/);
  });

  test('a hand-registered client (no DCR): its id, secret file and scopes are used', async () => {
    const t = setup();
    mkdirSync(join(t.home, 'secrets', 'connectors'), { recursive: true });
    writeFileSync(join(t.home, 'secrets', 'connectors', 'sl.client-secret'), 'shh\n');
    t.svc.add({
      name: 'sl',
      url: MCP,
      roles: ['captain'],
      clientId: 'app.1',
      scopes: ['a:read', 'b'],
    });
    const u = new URL((await t.svc.login('sl')).authorizeUrl);
    expect(u.searchParams.get('client_id')).toBe('app.1');
    expect(u.searchParams.get('scope')).toBe('a:read b');
    expect(t.remote.calls.some((c) => c.url === `${AS}/register`)).toBe(false);
    const state = u.searchParams.get('state') ?? '';
    expect((await t.svc.callback(new URLSearchParams({ state, code: 'the-code' }))).status).toBe(
      200,
    );
    const tokenCall = t.remote.calls.find((c) => c.url === `${AS}/token`);
    expect(new URLSearchParams(bodyText(tokenCall?.init?.body)).get('client_secret')).toBe('shh');
  });

  test('signed in but the server refuses MCP: the reason shows, and a good call clears it', async () => {
    const t = setup();
    const realFetch = t.remote.fetch;
    let refuse = true;
    const svc = new ConnectorsService({
      home: t.home,
      log: quietLog,
      port: () => 4321,
      runRole: (tok) => (tok === 'tok-captain' ? 'captain' : null),
      fetch: (url, init) =>
        refuse &&
        url === MCP &&
        init?.method === 'POST' &&
        bodyText(init.body).includes('initialize')
          ? Promise.resolve(new Response('App is not enabled for MCP', { status: 400 }))
          : realFetch(url, init),
    });
    svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
    const state = new URL((await svc.login('atl')).authorizeUrl).searchParams.get('state') ?? '';
    await svc.callback(new URLSearchParams({ state, code: 'the-code' }));
    expect(svc.list()[0]?.state).toBe('error');
    expect(svc.list()[0]?.lastError).toContain('App is not enabled for MCP');
    // Still offered to agents, so turning the setting on needs no new sign-in.
    expect(Object.keys(svc.serversFor('captain', 'tok-captain'))).toEqual(['atl']);
    refuse = false;
    const port = await proxyServer(svc);
    const r = await fetch(`http://127.0.0.1:${String(port)}/`, {
      method: 'POST',
      headers: { Authorization: 'Bearer tok-captain', 'Content-Type': 'application/json' },
      body: '{"jsonrpc":"2.0","id":1,"method":"initialize"}',
    });
    expect(r.status).toBe(200);
    expect(svc.list()[0]).toMatchObject({ state: 'connected', lastError: null });
  });

  test('tools ask by default; only listed ones run without asking', async () => {
    const t = setup();
    await signIn(t);
    expect(t.svc.list()[0]?.autoApprove).toEqual([]);
    expect(t.svc.autoApproveFor(['atl'])).toEqual({});
    t.svc.set('atl', { autoApprove: ['search'] });
    expect(t.svc.autoApproveFor(['atl', 'gone'])).toEqual({ atl: ['search'] });
    expect(t.svc.list()[0]?.roles).toEqual(['captain']);
  });

  test('a late return says the link expired, and signing in again clears it', async () => {
    const t = setup();
    t.svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
    const state = new URL((await t.svc.login('atl')).authorizeUrl).searchParams.get('state') ?? '';
    t.tick(31 * 60_000);
    const cb = await t.svc.callback(new URLSearchParams({ state, code: 'c' }));
    expect(cb).toMatchObject({ status: 400 });
    expect(cb.text).toContain('expired');
    expect(t.svc.list()[0]?.state).toBe('error');
    expect(t.svc.list()[0]?.lastError).toContain('expired');
    await t.svc.login('atl');
    expect(t.svc.list()[0]).toMatchObject({ state: 'needs_login', lastError: null });
  });

  test("agents get a proxy URL and their own run token, only for the connector's roles", async () => {
    const t = setup();
    await signIn(t);
    expect(t.svc.serversFor('captain', 'tok-captain')).toEqual({
      atl: {
        type: 'http',
        url: 'http://127.0.0.1:4321/mcp/atl',
        headers: { Authorization: 'Bearer tok-captain' },
      },
    });
    expect(t.svc.serversFor('worker', 'tok-worker')).toEqual({});
  });

  test('proxy: adds the real token, passes the session header, checks run and role', async () => {
    const t = setup();
    await signIn(t);
    const port = await proxyServer(t.svc);
    const call = (token: string) =>
      fetch(`http://127.0.0.1:${String(port)}/mcp/atl`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
        body: '{"jsonrpc":"2.0","id":1,"method":"tools/list"}',
      });
    const ok = await call('tok-captain');
    expect(ok.status).toBe(200);
    expect(ok.headers.get('mcp-session-id')).toBe('sess-1');
    const upstream = t.remote.calls.filter((c) => c.url === MCP).at(-1);
    expect(new Headers(upstream?.init?.headers).get('authorization')).toBe('Bearer at-1');
    expect((await call('nope')).status).toBe(401);
    expect((await call('tok-worker')).status).toBe(403);
  });

  test('proxy: refreshes an expiring token first, and once more after a 401', async () => {
    const t = setup();
    await signIn(t);
    const port = await proxyServer(t.svc);
    const call = () =>
      fetch(`http://127.0.0.1:${String(port)}/mcp/atl`, {
        method: 'POST',
        headers: { Authorization: 'Bearer tok-captain' },
        body: '{}',
      });
    t.tick(3600_000);
    expect((await call()).status).toBe(200);
    const refreshes = () =>
      t.remote.calls.filter(
        (c) =>
          c.url === `${AS}/token` &&
          new URLSearchParams(bodyText(c.init?.body)).get('grant_type') === 'refresh_token',
      ).length;
    expect(refreshes()).toBe(1);
    t.remote.revoke();
    expect((await call()).status).toBe(200);
    expect(refreshes()).toBe(2);
  });

  test('proxy: a remote that drops an open stream costs that call, not the daemon', async () => {
    const t = setup();
    const realFetch = t.remote.fetch;
    let drop = true;
    const svc = new ConnectorsService({
      home: t.home,
      log: quietLog,
      port: () => 4321,
      runRole: (tok) => (tok === 'tok-captain' ? 'captain' : null),
      fetch: async (url, init) => {
        const r = await realFetch(url, init);
        if (!drop || url !== MCP || r.status !== 200) return r;
        // What undici surfaces when mcp.atlassian.com resets an idle SSE connection.
        const body = new ReadableStream<Uint8Array>({
          start(c) {
            c.enqueue(new TextEncoder().encode('event: message\ndata: {}\n\n'));
            setTimeout(() => {
              c.error(new TypeError('terminated', { cause: new Error('read ECONNRESET') }));
            }, 20);
          },
        });
        return new Response(body, { headers: { 'Content-Type': 'text/event-stream' } });
      },
    });
    svc.add({ name: 'atl', url: MCP, roles: ['captain'] });
    const state = new URL((await svc.login('atl')).authorizeUrl).searchParams.get('state') ?? '';
    await svc.callback(new URLSearchParams({ state, code: 'the-code' }));
    const port = await proxyServer(svc);
    const call = () =>
      fetch(`http://127.0.0.1:${String(port)}/mcp/atl`, {
        method: 'GET',
        headers: { Authorization: 'Bearer tok-captain', Accept: 'text/event-stream' },
      });
    const dropped = await call();
    expect(dropped.status).toBe(200);
    // Before the fix this was an unhandled 'error' event: vitest fails the run, launchd restarts captaind.
    await expect(dropped.text()).rejects.toThrow();
    drop = false;
    const next = await call();
    expect(next.status).toBe(200);
    expect(await next.text()).toContain('jsonrpc');
  });

  test('a new web port means a new redirect: the client registers again', async () => {
    const t = setup();
    await signIn(t);
    t.setPort(5555);
    const { authorizeUrl } = await t.svc.login('atl');
    expect(new URL(authorizeUrl).searchParams.get('redirect_uri')).toBe(
      'http://127.0.0.1:5555/oauth/callback',
    );
    expect(t.remote.calls.filter((c) => c.url === `${AS}/register`)).toHaveLength(2);
  });

  test('remove forgets the tokens', async () => {
    const t = setup();
    await signIn(t);
    expect(t.svc.remove('atl')).toBe(true);
    expect(t.svc.list()).toEqual([]);
    expect(() => statSync(join(t.home, 'secrets', 'connectors', 'atl.json'))).toThrow();
  });
});

function bodyText(body: unknown): string {
  return typeof body === 'string' ? body : '';
}
