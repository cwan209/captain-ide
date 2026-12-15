import { randomBytes } from 'node:crypto';
import { readFile, realpath } from 'node:fs/promises';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import { extname, join, sep } from 'node:path';
import type { Duplex } from 'node:stream';
import { WebSocketServer, type WebSocket } from 'ws';
import { METHODS, contentSecurityPolicy, injectNonce } from '@captain/protocol';
import type { Logger } from '../../log.ts';
import { handleConnection, type ConnectionDeps, type FrameStream } from '../connection.ts';
import type { WebAuth } from './auth.ts';
import type { WebConfirm } from './confirm.ts';

/**
 * The browser shell's server (§9.4, §22.6): the built UI as static files and one WebSocket that
 * carries exactly the socket protocol's frames. Loopback only. Any web page can make the browser
 * send requests here, so every request is checked:
 * - Host must name this server (DNS rebinding);
 * - the WebSocket handshake's Origin must be this server's own origin (cross-site WebSocket);
 * - a session cookie from a one-time login link is required for everything but /auth.
 * No CORS headers are ever sent, and GET changes no state except redeeming a login code.
 */
export const LOOPBACK = '127.0.0.1';
/** Frames are small; a terminal snapshot is the largest thing a client legitimately sends. */
const MAX_WS_MESSAGE = 16 * 1024 * 1024;

const TYPES: Readonly<Record<string, string>> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.woff2': 'font/woff2',
  '.wasm': 'application/wasm',
  '.map': 'application/json',
  '.ttf': 'font/ttf',
};

export interface WebServerDeps {
  port: number;
  /** Built UI (vite output with index.html). Missing: a page says how to build it. */
  uiDir: string;
  auth: WebAuth;
  connection: ConnectionDeps;
  /**
   * The confirm page for destructive calls, on its own port: a second origin, so the app's page can
   * neither script nor frame it (§22.6). Without it, destructive calls from the browser are refused.
   */
  confirm?: { store: WebConfirm; port: number };
  /**
   * Connectors (§15): the OAuth redirect (authenticated by its one-time state) and the agents' MCP
   * proxy (authenticated by the run token). Neither uses the browser session.
   */
  connectors?: {
    callback(params: URLSearchParams): Promise<{ status: number; text: string }>;
    proxy(name: string, req: IncomingMessage, res: ServerResponse): Promise<void>;
  };
  log: Logger;
}

export interface WebServer {
  server: Server;
  /** The port actually bound (differs from deps.port only when 0 was asked for, in tests). */
  port: number;
  /** The confirm page's port; null when it is off or could not bind. */
  confirmPort: number | null;
  close(): Promise<void>;
}

export function cookieName(port: number): string {
  // Cookies ignore ports: the real and the dev daemon on one machine would overwrite each other.
  return `captain_session_${String(port)}`;
}

function readCookie(req: IncomingMessage, name: string): string | undefined {
  for (const part of (req.headers.cookie ?? '').split(';')) {
    const i = part.indexOf('=');
    if (i > 0 && part.slice(0, i).trim() === name) return part.slice(i + 1).trim();
  }
  return undefined;
}

/** Host header values that name this server. Anything else is a rebinding attempt or a mistake. */
export function allowedHosts(port: number): ReadonlySet<string> {
  const p = String(port);
  return new Set([`127.0.0.1:${p}`, `localhost:${p}`]);
}

const BASE_HEADERS = {
  'X-Content-Type-Options': 'nosniff',
  'Referrer-Policy': 'no-referrer',
  'Cache-Control': 'no-store',
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Resource-Policy': 'same-origin',
} as const;

/** A WebSocket as the connection's byte stream: one binary message = one chunk. */
function wsStream(ws: WebSocket): FrameStream {
  return {
    write: (bytes) => {
      ws.send(bytes, { binary: true });
    },
    end: (bytes?: Uint8Array) => {
      if (bytes !== undefined) ws.send(bytes, { binary: true });
      ws.close(1000);
    },
    destroy: () => {
      ws.terminate();
    },
    get destroyed() {
      return ws.readyState === ws.CLOSING || ws.readyState === ws.CLOSED;
    },
    get writableLength() {
      return ws.bufferedAmount;
    },
    on: ((event: 'data' | 'error' | 'close', listener: (arg?: unknown) => void) => {
      if (event === 'data') {
        ws.on('message', (data, isBinary) => {
          // Text frames are not part of the protocol.
          if (!isBinary) {
            ws.close(1003);
            return;
          }
          listener(
            Array.isArray(data)
              ? Buffer.concat(data)
              : Buffer.isBuffer(data)
                ? data
                : Buffer.from(new Uint8Array(data)),
          );
        });
      } else ws.on(event, listener);
      return undefined;
    }) as FrameStream['on'],
  };
}

export async function startWebServer(deps: WebServerDeps): Promise<WebServer> {
  const wss = new WebSocketServer({ noServer: true, maxPayload: MAX_WS_MESSAGE });
  const sockets = new Set<WebSocket>();
  const offRevoke = deps.auth.onRevoke(() => {
    for (const ws of sockets) ws.close(4401, 'signed out');
  });
  let port = deps.port;
  let hosts = allowedHosts(port);
  const cookie = () => cookieName(port);

  const send = (res: ServerResponse, status: number, body: string, headers = {}) => {
    res.writeHead(status, {
      ...BASE_HEADERS,
      'Content-Type': 'text/plain; charset=utf-8',
      ...headers,
    });
    res.end(body);
  };

  const serveFile = async (res: ServerResponse, urlPath: string) => {
    const root = await realpath(deps.uiDir).catch(() => null);
    if (root === null) {
      send(res, 503, 'The browser UI is not built. Run: pnpm --filter @captain/ui build:web\n');
      return;
    }
    const rel = urlPath === '/' ? 'index.html' : decodeURIComponent(urlPath.slice(1));
    let file = await realpath(join(root, rel)).catch(() => null);
    // Unknown paths are client-side routes: hand them the app.
    if (file === null && extname(rel) === '') file = join(root, 'index.html');
    if (file === null || (file !== root && !file.startsWith(root + sep))) {
      send(res, 404, 'not found\n');
      return;
    }
    const body = await readFile(file).catch(() => null);
    if (body === null) {
      send(res, 404, 'not found\n');
      return;
    }
    const nonce = randomBytes(18).toString('base64');
    const isHtml = extname(file) === '.html';
    res.writeHead(200, {
      ...BASE_HEADERS,
      'Content-Type': TYPES[extname(file)] ?? 'application/octet-stream',
      'Content-Security-Policy': contentSecurityPolicy(nonce),
    });
    res.end(
      isHtml
        ? injectNonce(body.toString('utf8'), nonce).replaceAll(
            '__CAPTAIN_BUILD_HASH__',
            deps.connection.buildHash,
          )
        : body,
    );
  };

  const onRequest = async (req: IncomingMessage, res: ServerResponse) => {
    if (!hosts.has(req.headers.host ?? '')) {
      send(res, 421, 'wrong host\n');
      return;
    }
    const url = new URL(req.url ?? '/', `http://${req.headers.host ?? LOOPBACK}`);
    const mcp = /^\/mcp\/([a-z][a-z0-9-]{0,31})$/.exec(url.pathname);
    if (mcp?.[1] !== undefined && deps.connectors !== undefined) {
      // No browser has business here: a page could otherwise drive an agent's connector.
      if (req.headers.origin !== undefined) {
        send(res, 403, 'forbidden\n');
        return;
      }
      await deps.connectors.proxy(mcp[1], req, res);
      return;
    }
    if (req.method !== 'GET' && req.method !== 'HEAD') {
      send(res, 405, 'method not allowed\n', { Allow: 'GET' });
      return;
    }
    if (url.pathname === '/oauth/callback' && deps.connectors !== undefined) {
      const r = await deps.connectors.callback(url.searchParams);
      send(res, r.status, `${r.text}\n`);
      return;
    }
    if (url.pathname === '/auth') {
      const session = deps.auth.redeem(url.searchParams.get('code') ?? '');
      if (session === null) {
        send(res, 401, 'This login link is used or expired. Run `capi open` again.\n');
        return;
      }
      // Redirect drops the code from the address bar and history.
      res.writeHead(303, {
        ...BASE_HEADERS,
        Location: '/',
        'Set-Cookie': `${cookie()}=${session}; HttpOnly; SameSite=Strict; Path=/; Max-Age=${String(30 * 24 * 3600)}`,
      });
      res.end();
      return;
    }
    if (!deps.auth.verify(readCookie(req, cookie()))) {
      send(res, 401, 'Not signed in. Run `capi open` in a terminal to get a login link.\n');
      return;
    }
    await serveFile(res, url.pathname);
  };

  const refuse = (socket: Duplex, status: string) => {
    socket.end(`HTTP/1.1 ${status}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
  };

  const server = createServer((req, res) => {
    onRequest(req, res).catch((err: unknown) => {
      deps.log.warn('web request failed', { error: String(err) });
      if (!res.headersSent) send(res, 500, 'error\n');
      else res.destroy();
    });
  });
  server.on('upgrade', (req, socket, head) => {
    const host = req.headers.host ?? '';
    if (!hosts.has(host)) {
      refuse(socket, '421 Misdirected Request');
      return;
    }
    // Browsers always send Origin on a WebSocket handshake; its absence means a non-browser client,
    // which has no business here (agents and the capi CLI use the Unix socket).
    if (req.headers.origin !== `http://${host}`) {
      refuse(socket, '403 Forbidden');
      return;
    }
    if (new URL(req.url ?? '/', `http://${host}`).pathname !== '/ws') {
      refuse(socket, '404 Not Found');
      return;
    }
    if (!deps.auth.verify(readCookie(req, cookie()))) {
      refuse(socket, '401 Unauthorized');
      return;
    }
    wss.handleUpgrade(req, socket, head, (ws) => {
      sockets.add(ws);
      ws.on('close', () => sockets.delete(ws));
      handleConnection(wsStream(ws), deps.connection, {
        preauthenticated: { actor: 'user', kind: 'user', run: null },
        confirmGrant: (method, params) => deps.confirm?.store.consume(method, params) ?? false,
      });
    });
  });

  port = await listen(server, deps.port);
  hosts = allowedHosts(port);

  let confirmServer: Server | null = null;
  let confirmPort: number | null = null;
  if (deps.confirm !== undefined) {
    const candidate = confirmPageServer(deps.confirm.store, deps.auth, cookie, deps.log);
    try {
      confirmPort = await listen(candidate.server, deps.confirm.port);
      candidate.setPort(confirmPort);
      confirmServer = candidate.server;
    } catch (err) {
      deps.log.warn('confirm page not started: destructive actions in the browser are refused', {
        error: String(err),
      });
    }
  }

  const closeServer = (s: Server) =>
    new Promise<void>((resolve) => {
      s.close(() => {
        resolve();
      });
      s.closeAllConnections();
    });
  return {
    server,
    port,
    confirmPort,
    close: async () => {
      offRevoke();
      for (const ws of sockets) ws.terminate();
      wss.close();
      await Promise.all([
        closeServer(server),
        ...(confirmServer === null ? [] : [closeServer(confirmServer)]),
      ]);
    },
  };
}

function listen(server: Server, port: number): Promise<number> {
  return new Promise<number>((resolve, reject) => {
    server.once('error', reject);
    // Loopback only, by construction: there is no setting for the address (§22.6).
    server.listen(port, LOOPBACK, () => {
      server.off('error', reject);
      const addr = server.address();
      resolve(addr !== null && typeof addr === 'object' ? addr.port : port);
    });
  });
}

function escapeHtml(text: string): string {
  return text
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

const PAGE_STYLE = `body{font:15px/1.5 -apple-system,system-ui,sans-serif;max-width:42rem;margin:3rem auto;padding:0 1rem;color:#1d1d1f}
h1{font-size:1.25rem}code,pre{font:13px ui-monospace,Menlo,monospace}pre{background:#f4f4f6;padding:.75rem;border-radius:6px;white-space:pre-wrap;word-break:break-all}
.page{border-left:3px solid #c8c8d0;padding-left:.75rem;color:#555}.row{display:flex;gap:.75rem;margin-top:1.5rem}
button{font:inherit;padding:.5rem 1rem;border-radius:6px;border:1px solid #bbb;background:#fff;cursor:pointer}button.yes{background:#c62828;border-color:#c62828;color:#fff}`;

function page(title: string, inner: string): { html: string; csp: string } {
  const nonce = randomBytes(18).toString('base64');
  return {
    html: `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${escapeHtml(title)}</title><style nonce="${nonce}">${PAGE_STYLE}</style></head><body>${inner}</body></html>`,
    // No scripts at all: the page is plain HTML and one form.
    csp: `default-src 'none'; style-src 'nonce-${nonce}'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'`,
  };
}

/**
 * The confirm page (§22.6). It shows what the daemon knows (the method, its summary and the exact
 * params the grant will cover) apart from what the asking page wrote, and answers with a form POST
 * that must come from this origin and carry the page's token.
 */
function confirmPageServer(
  store: WebConfirm,
  auth: WebAuth,
  cookie: () => string,
  log: Logger,
): { server: Server; setPort(port: number): void } {
  let hosts: ReadonlySet<string> = new Set();
  const reply = (res: ServerResponse, status: number, title: string, inner: string) => {
    const p = page(title, inner);
    res.writeHead(status, {
      ...BASE_HEADERS,
      'Content-Type': 'text/html; charset=utf-8',
      'Content-Security-Policy': p.csp,
      'X-Frame-Options': 'DENY',
      // no-referrer would make the browser send `Origin: null` on the form POST, which the origin
      // check must refuse; same-origin keeps the real origin and still sends nothing elsewhere.
      'Referrer-Policy': 'same-origin',
    });
    res.end(p.html);
  };
  const done = (res: ServerResponse, text: string) => {
    reply(res, 200, 'Captain', `<h1>${escapeHtml(text)}</h1><p>You can close this tab.</p>`);
  };

  const readForm = (req: IncomingMessage): Promise<URLSearchParams | null> =>
    new Promise((resolve) => {
      if (!(req.headers['content-type'] ?? '').startsWith('application/x-www-form-urlencoded')) {
        resolve(null);
        return;
      }
      const chunks: Buffer[] = [];
      let size = 0;
      req.on('data', (c: Buffer) => {
        size += c.length;
        if (size > 4096) {
          resolve(null);
          req.destroy();
          return;
        }
        chunks.push(c);
      });
      req.on('end', () => {
        resolve(new URLSearchParams(Buffer.concat(chunks).toString('utf8')));
      });
      req.on('error', () => {
        resolve(null);
      });
    });

  const onRequest = async (req: IncomingMessage, res: ServerResponse) => {
    const host = req.headers.host ?? '';
    if (!hosts.has(host)) {
      reply(res, 421, 'Captain', '<h1>Wrong host</h1>');
      return;
    }
    const match = /^\/confirm\/([\w-]{1,64})$/.exec(
      new URL(req.url ?? '/', `http://${host}`).pathname,
    );
    const id = match?.[1];
    if (id === undefined) {
      reply(res, 404, 'Captain', '<h1>Not found</h1>');
      return;
    }
    if (!auth.verify(readCookie(req, cookie()))) {
      reply(res, 401, 'Captain', '<h1>Not signed in</h1><p>Run <code>capi open</code> first.</p>');
      return;
    }
    if (req.method === 'POST') {
      // A form on any other page (the app's own included) is a different origin.
      if (req.headers.origin !== `http://${host}`) {
        reply(res, 403, 'Captain', '<h1>Refused</h1>');
        return;
      }
      const form = await readForm(req);
      const decision = form?.get('decision');
      if (form === null || (decision !== 'yes' && decision !== 'no')) {
        reply(res, 400, 'Captain', '<h1>Bad request</h1>');
        return;
      }
      if (!store.decide(id, form.get('token') ?? '', decision === 'yes')) {
        reply(
          res,
          410,
          'Captain',
          '<h1>This question is closed</h1><p>It was answered or expired.</p>',
        );
        return;
      }
      log.info('web confirm answered', { id, decision });
      done(res, decision === 'yes' ? 'Confirmed' : 'Cancelled');
      return;
    }
    if (req.method !== 'GET' && req.method !== 'HEAD') {
      res.writeHead(405, { ...BASE_HEADERS, Allow: 'GET, POST' });
      res.end();
      return;
    }
    const ask = store.pending(id);
    if (ask === null) {
      reply(
        res,
        410,
        'Captain',
        '<h1>This question is closed</h1><p>It was answered or expired.</p>',
      );
      return;
    }
    const def = (METHODS as Readonly<Record<string, { summary: string } | undefined>>)[ask.method];
    const params = ask.params === undefined ? 'null' : JSON.stringify(ask.params, null, 2);
    reply(
      res,
      200,
      `Confirm ${ask.method}`,
      `<h1>Captain asks you to confirm</h1>
<p><code>${escapeHtml(ask.method)}</code>${def === undefined ? '' : ` — ${escapeHtml(def.summary)}`}</p>
<p>Exactly this call, once, within 30 seconds:</p>
<pre>${escapeHtml(params.length > 4000 ? `${params.slice(0, 4000)}…` : params)}</pre>
<p>The page that asked says:</p>
<div class="page"><p><strong>${escapeHtml(ask.title)}</strong></p><p>${escapeHtml(ask.body)}</p><p>${escapeHtml(ask.action)}</p></div>
<form method="post" class="row">
<input type="hidden" name="token" value="${escapeHtml(ask.token)}">
<button class="yes" name="decision" value="yes">Confirm ${escapeHtml(ask.method)}</button>
<button name="decision" value="no">Cancel</button>
</form>`,
    );
  };

  const server = createServer((req, res) => {
    onRequest(req, res).catch((err: unknown) => {
      log.warn('confirm page request failed', { error: String(err) });
      if (!res.headersSent) reply(res, 500, 'Captain', '<h1>Error</h1>');
      else res.destroy();
    });
  });
  return {
    server,
    setPort: (port) => {
      hosts = allowedHosts(port);
    },
  };
}
