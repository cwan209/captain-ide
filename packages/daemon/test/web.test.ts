import { mkdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { request } from 'node:http';
import { join } from 'node:path';
import { FrameDecoder, PROTOCOL_VERSION, encodeFrame, type CallOptions } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { WebSocket } from 'ws';
import type { ConnectionDeps } from '../src/server/connection.ts';
import { WebAuth } from '../src/server/web/auth.ts';
import { WebConfirm, canonicalJson } from '../src/server/web/confirm.ts';
import { cookieName, startWebServer, type WebServer } from '../src/server/web/server.ts';
import { quietLog, tmpHome } from './helpers.ts';

const cleanup: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const f of cleanup.splice(0).reverse()) await f();
});

interface Seen {
  method: string;
  opts: CallOptions | undefined;
  actor: string;
}

async function setup(opts: { now?: () => number } = {}) {
  const home = tmpHome();
  const uiDir = join(home, 'ui');
  mkdirSync(uiDir);
  writeFileSync(
    join(uiDir, 'index.html'),
    '<meta name="csp-nonce" content="__CAPTAIN_CSP_NONCE__"><meta name="b" content="__CAPTAIN_BUILD_HASH__">',
  );
  writeFileSync(join(home, 'secret.txt'), 'outside the ui dir');
  const auth = new WebAuth({
    path: join(home, 'web-sessions.json'),
    ...(opts.now === undefined ? {} : { nowMs: opts.now }),
  });
  const seen: Seen[] = [];
  const confirm = new WebConfirm();
  const connection: ConnectionDeps = {
    dispatcher: {
      dispatch: (caller, method, _params, callOpts) => {
        seen.push({ method, opts: callOpts, actor: caller.actor });
        return Promise.resolve({ ok: true, result: { method } });
      },
    },
    events: { read: () => [], onCommitted: () => () => undefined },
    identity: { userKey: Buffer.from('k'.repeat(64)), verifyRunToken: () => null },
    terminal: {} as never,
    buildHash: 'b123',
    daemonEpoch: () => 7,
    log: quietLog,
  };
  const web: WebServer = await startWebServer({
    port: 0,
    uiDir,
    auth,
    connection,
    log: quietLog,
    confirm: { store: confirm, port: 0 },
  });
  cleanup.push(
    () => web.close(),
    () => {
      rmSync(home, { recursive: true, force: true });
    },
  );
  const origin = `http://127.0.0.1:${String(web.port)}`;
  const login = async (): Promise<string> => {
    const { code } = auth.mintCode();
    const r = await get(web.port, `/auth?code=${code}`);
    expect(r.status).toBe(303);
    const set = r.headers['set-cookie']?.[0] ?? '';
    expect(set).toMatch(/HttpOnly; SameSite=Strict; Path=\//);
    return set.split(';')[0] ?? '';
  };
  return { home, auth, web, seen, origin, login, confirm };
}

function get(
  port: number,
  path: string,
  headers: Record<string, string> = {},
  method = 'GET',
  body?: string,
): Promise<{
  status: number;
  headers: Record<string, string[] | string | undefined>;
  body: string;
}> {
  return new Promise((resolve, reject) => {
    const req = request(
      {
        host: '127.0.0.1',
        port,
        path,
        method,
        headers: { host: `127.0.0.1:${String(port)}`, ...headers },
      },
      (res) => {
        let body = '';
        res.on('data', (c: Buffer) => (body += c.toString()));
        res.on('end', () => {
          resolve({ status: res.statusCode ?? 0, headers: res.headers, body });
        });
      },
    );
    req.on('error', reject);
    req.end(body);
  });
}

/** Opens a WebSocket; resolves with it once open, or with the HTTP status that refused it. */
function ws(url: string, headers: Record<string, string>): Promise<WebSocket | number> {
  return new Promise((resolve) => {
    const sock = new WebSocket(url, { headers });
    sock.on('open', () => {
      resolve(sock);
    });
    sock.on('unexpected-response', (_req, res) => {
      resolve(res.statusCode ?? 0);
    });
    sock.on('error', () => undefined);
  });
}

function frames(sock: WebSocket): () => Promise<unknown> {
  const dec = new FrameDecoder();
  const queue: unknown[] = [];
  const waiters: ((m: unknown) => void)[] = [];
  sock.on('message', (data: Buffer) => {
    for (const m of dec.push(new Uint8Array(data))) {
      const w = waiters.shift();
      if (w === undefined) queue.push(m);
      else w(m);
    }
  });
  return () =>
    queue.length > 0
      ? Promise.resolve(queue.shift())
      : new Promise((r) => {
          waiters.push(r);
        });
}

const hello = encodeFrame({
  t: 'hello',
  protocol: PROTOCOL_VERSION,
  buildHash: 'b123',
  client: { kind: 'browser', version: 'b123' },
  mode: 'control',
});

describe('browser shell server (§22.6)', () => {
  test('nothing without a session; a login code works once and only for 60 s', async () => {
    let now = 1_000_000;
    const { web, auth } = await setup({ now: () => now });
    expect((await get(web.port, '/')).status).toBe(401);

    const { code } = auth.mintCode();
    expect((await get(web.port, `/auth?code=${code}`)).status).toBe(303);
    expect((await get(web.port, `/auth?code=${code}`)).status).toBe(401);

    const late = auth.mintCode();
    now += 61_000;
    expect((await get(web.port, `/auth?code=${late.code}`)).status).toBe(401);
  });

  test('pages carry the strict headers and a fresh nonce; no CORS; GET only; no path escape', async () => {
    const { web, login } = await setup();
    const cookie = await login();
    const r = await get(web.port, '/', { cookie });
    expect(r.status).toBe(200);
    expect(r.headers['content-security-policy']).toMatch(/frame-ancestors 'none'/);
    expect(r.headers['x-content-type-options']).toBe('nosniff');
    expect(r.headers['referrer-policy']).toBe('no-referrer');
    expect(r.headers['cache-control']).toBe('no-store');
    expect(r.headers['access-control-allow-origin']).toBeUndefined();
    expect(r.body).not.toContain('__CAPTAIN_CSP_NONCE__');
    expect(r.body).toContain('content="b123"');
    expect((await get(web.port, '/', { cookie }, 'POST')).status).toBe(405);
    expect((await get(web.port, '/%2e%2e/secret.txt', { cookie })).status).toBe(404);
  });

  test('DNS rebinding: a foreign Host is refused, page and WebSocket', async () => {
    const { web, login, origin } = await setup();
    const cookie = await login();
    expect(
      (await get(web.port, '/', { cookie, host: `evil.example:${String(web.port)}` })).status,
    ).toBe(421);
    const r = await ws(`ws://127.0.0.1:${String(web.port)}/ws`, {
      cookie,
      origin,
      host: `evil.example:${String(web.port)}`,
    });
    expect(r).toBe(421);
  });

  test('cross-site WebSocket: wrong or missing Origin refused, no cookie refused', async () => {
    const { web, login, origin } = await setup();
    const cookie = await login();
    const url = `ws://127.0.0.1:${String(web.port)}/ws`;
    expect(await ws(url, { cookie, origin: 'http://127.0.0.1:3000' })).toBe(403);
    expect(await ws(url, { cookie, origin: 'http://localhost.evil.example' })).toBe(403);
    expect(await ws(url, { cookie })).toBe(403);
    expect(await ws(url, { origin })).toBe(401);
  });

  test('a signed-in WebSocket speaks the socket protocol as the user; page "confirmed" is not trusted', async () => {
    const { web, login, origin, seen, confirm } = await setup();
    const cookie = await login();
    const sock = await ws(`ws://127.0.0.1:${String(web.port)}/ws`, { cookie, origin });
    if (typeof sock === 'number') throw new Error(`refused ${String(sock)}`);
    const next = frames(sock);
    sock.send(hello);
    expect(await next()).toMatchObject({ t: 'welcome', actor: 'user', daemonEpoch: 7 });
    let id = 0;
    const del = async (ids: string[]) => {
      id += 1;
      sock.send(
        encodeFrame({
          t: 'req',
          id,
          method: 'task.delete',
          params: { ids },
          opts: { confirmed: true },
        }),
      );
      expect(await next()).toMatchObject({ t: 'res', id, ok: true });
      return seen.at(-1)?.opts?.confirmed;
    };

    expect(await del(['t1'])).toBeUndefined();

    // The person answers yes on the confirm page: that exact call, once.
    const asked = confirm.start({
      method: 'task.delete',
      params: { ids: ['t1'] },
      title: 't',
      body: 'b',
      action: 'a',
    });
    const page = confirm.pending(asked.id);
    expect(confirm.decide(asked.id, page?.token ?? '', true)).toBe(true);
    expect(await del(['t2'])).toBeUndefined();
    expect(await del(['t1'])).toBe(true);
    expect(await del(['t1'])).toBeUndefined();
    sock.close();
  });

  test('confirm page: second origin, signed in, no scripts, POST only from itself with its token', async () => {
    const { web, login, origin, confirm } = await setup();
    const cookie = await login();
    const port = web.confirmPort ?? 0;
    expect(port).toBeGreaterThan(0);
    expect(port).not.toBe(web.port);
    const self = `http://127.0.0.1:${String(port)}`;
    const asked = confirm.start({
      method: 'task.delete',
      params: { ids: ['t1'] },
      title: '<script>alert(1)</script>',
      body: 'Delete it',
      action: 'Delete',
    });
    const path = `/confirm/${asked.id}`;

    expect((await get(port, path)).status).toBe(401);
    expect((await get(port, path, { cookie, host: `evil.test:${String(port)}` })).status).toBe(421);

    const page = await get(port, path, { cookie });
    expect(page.status).toBe(200);
    expect(page.headers['x-frame-options']).toBe('DENY');
    // no-referrer would make the browser send `Origin: null` on the form POST.
    expect(page.headers['referrer-policy']).toBe('same-origin');
    const csp = String(page.headers['content-security-policy']);
    expect(csp).toContain("default-src 'none'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).not.toContain('script-src');
    expect(page.body).not.toContain('<script>');
    expect(page.body).toContain('&lt;script&gt;');
    expect(page.body).toContain('task.delete');
    const token = /name="token" value="([^"]+)"/.exec(page.body)?.[1] ?? '';
    expect(token).not.toBe('');

    const form = { 'content-type': 'application/x-www-form-urlencoded', cookie };
    const post = (headers: Record<string, string>, body: string) =>
      get(port, path, { ...form, ...headers }, 'POST', body);
    // The app's own page (or any other) cannot answer for the person.
    expect((await post({ origin }, `token=${token}&decision=yes`)).status).toBe(403);
    expect((await post({}, `token=${token}&decision=yes`)).status).toBe(403);
    expect((await post({ origin: self }, 'token=wrong&decision=yes')).status).toBe(410);
    expect(confirm.status(asked.id)).toBe('pending');

    const yes = await post({ origin: self }, `token=${token}&decision=yes`);
    expect(yes.status).toBe(200);
    expect(confirm.status(asked.id)).toBe('confirmed');
    // Answered: the page is closed and cannot be answered again.
    expect((await get(port, path, { cookie })).status).toBe(410);
    expect((await post({ origin: self }, `token=${token}&decision=no`)).status).toBe(410);
  });

  test('confirm store: unanswered questions expire; a yes is spent within 30 s or never', () => {
    let now = 1_000_000;
    const store = new WebConfirm({ now: () => now });
    const a = store.start({
      method: 'm',
      params: { b: 1, a: [2] },
      title: '',
      body: '',
      action: '',
    });
    now += 121_000;
    expect(store.status(a.id)).toBe('expired');
    expect(store.pending(a.id)).toBeNull();

    const b = store.start({
      method: 'm',
      params: { b: 1, a: [2] },
      title: '',
      body: '',
      action: '',
    });
    store.decide(b.id, store.pending(b.id)?.token ?? '', true);
    now += 31_000;
    expect(store.consume('m', { a: [2], b: 1 })).toBe(false);
    expect(canonicalJson({ b: 1, a: [2], c: undefined })).toBe('{"a":[2],"b":1}');
  });

  test('logout --all closes open tabs and the session stops working; sessions file is 0600', async () => {
    const { web, login, origin, auth, home } = await setup();
    const cookie = await login();
    expect(statSync(join(home, 'web-sessions.json')).mode & 0o777).toBe(0o600);
    expect(auth.list()).toHaveLength(1);
    const sock = await ws(`ws://127.0.0.1:${String(web.port)}/ws`, { cookie, origin });
    if (typeof sock === 'number') throw new Error('refused');
    const closed = new Promise<number>((r) =>
      sock.on('close', (code: number) => {
        r(code);
      }),
    );
    expect(auth.revokeAll()).toBe(1);
    expect(await closed).toBe(4401);
    expect((await get(web.port, '/', { cookie })).status).toBe(401);
  });

  test('sessions survive a restart (hashes on disk), and the cookie name carries the port', async () => {
    const { home, login, web } = await setup();
    const cookie = await login();
    expect(cookie.startsWith(`${cookieName(web.port)}=`)).toBe(true);
    const again = new WebAuth({ path: join(home, 'web-sessions.json') });
    expect(again.verify(cookie.split('=')[1])).toBe(true);
  });
});
