import { randomBytes } from 'node:crypto';
import { mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import type { ReadableStream as WebReadableStream } from 'node:stream/web';
import {
  CaptainError,
  ConnectorSchema,
  RoleSchema,
  type Connector,
  type Role,
} from '@captain/protocol';
import { z } from 'zod';
import type { Logger } from '../../log.ts';
import {
  ConnectorSecretSchema,
  authorizeUrl,
  discover,
  exchangeCode,
  pkce,
  refresh,
  register,
  type ConnectorSecret,
  type Fetch,
} from './oauth.ts';

/** connectors.json: what may be shown and read by anyone; tokens live in secrets/connectors/. */
const StoredSchema = z.object({
  name: z.string(),
  url: z.string(),
  roles: z.array(RoleSchema),
  autoApprove: z.array(z.string()).default([]),
  /** A client registered by hand (no dynamic registration, e.g. Slack); its secret is a file. */
  clientId: z.string().optional(),
  scopes: z.array(z.string()).default([]),
  lastError: z.string().nullable().default(null),
});
type Stored = z.infer<typeof StoredSchema>;
const FileSchema = z.object({ connectors: z.array(StoredSchema) });

/** A sign-in started but not finished: lives only in memory, for 10 minutes. */
interface Pending {
  name: string;
  verifier: string;
  expiresAtMs: number;
}
/** Picking a site and reading the consent page takes a while; the code itself is short-lived. */
const LOGIN_TTL_MS = 30 * 60_000;
/** Expired logins are kept this long so a late return can say which connector failed. */
const LOGIN_KEEP_MS = 24 * 60 * 60_000;
/** Refresh this long before the token says it expires. */
const REFRESH_EARLY_MS = 60_000;

/** Request headers passed to the MCP server; everything else (cookies, Host…) stays here. */
const FORWARD_REQUEST = [
  'content-type',
  'accept',
  'mcp-session-id',
  'mcp-protocol-version',
  'last-event-id',
];
const FORWARD_RESPONSE = ['content-type', 'mcp-session-id', 'cache-control'];

export interface ConnectorsDeps {
  home: string;
  log: Logger;
  /** The daemon's loopback web port: the OAuth redirect and the agents' proxy live there. */
  port(): number | null;
  /** Run token → its role, for live runs only. */
  runRole(token: string): Role | null;
  fetch?: Fetch;
  nowMs?: () => number;
}

/**
 * Connectors (§15): MCP servers the daemon signs in to on the person's behalf. Agents get a
 * proxy URL on the daemon's loopback port and their own run token; the proxy checks the run's
 * role and adds the real access token, refreshing it as needed. No token reaches an agent.
 */
export class ConnectorsService {
  private readonly d: ConnectorsDeps;
  private readonly pending = new Map<string, Pending>();
  /** States that already signed in, so a pasted copy of the same return can say so. */
  private readonly finished = new Map<string, string>();
  private readonly fetch: Fetch;
  private readonly now: () => number;
  private readonly refreshing = new Map<string, Promise<string>>();

  constructor(deps: ConnectorsDeps) {
    this.d = deps;
    this.fetch = deps.fetch ?? ((u, i) => fetch(u, i));
    this.now = deps.nowMs ?? Date.now;
  }

  private get file(): string {
    return join(this.d.home, 'connectors.json');
  }

  private secretFile(name: string): string {
    return join(this.d.home, 'secrets', 'connectors', `${name}.json`);
  }

  private readAll(): Stored[] {
    try {
      return FileSchema.parse(JSON.parse(readFileSync(this.file, 'utf8'))).connectors;
    } catch {
      return [];
    }
  }

  private writeAll(items: Stored[]): void {
    atomicWrite(this.file, `${JSON.stringify({ connectors: items }, null, 2)}\n`);
  }

  /** secrets/connectors/<name>.client-secret, written by the person; absent for a public client. */
  private manualClientSecret(name: string): { clientSecret?: string } {
    try {
      const file = join(this.d.home, 'secrets', 'connectors', `${name}.client-secret`);
      const v = readFileSync(file, 'utf8').trim();
      return v === '' ? {} : { clientSecret: v };
    } catch {
      return {};
    }
  }

  private readSecret(name: string): ConnectorSecret | null {
    try {
      return ConnectorSecretSchema.parse(JSON.parse(readFileSync(this.secretFile(name), 'utf8')));
    } catch {
      return null;
    }
  }

  private writeSecret(name: string, s: ConnectorSecret): void {
    mkdirSync(join(this.d.home, 'secrets', 'connectors'), { recursive: true, mode: 0o700 });
    atomicWrite(this.secretFile(name), `${JSON.stringify(s)}\n`);
  }

  private get(name: string): Stored {
    const c = this.readAll().find((x) => x.name === name);
    if (c === undefined) throw new CaptainError('not_found', `no connector ${name}`);
    return c;
  }

  private view(c: Stored): Connector {
    const s = this.readSecret(c.name);
    const signedIn = s?.accessToken !== undefined || s?.refreshToken !== undefined;
    return ConnectorSchema.parse({
      name: c.name,
      url: c.url,
      roles: c.roles,
      autoApprove: c.autoApprove,
      state: c.lastError !== null ? 'error' : signedIn ? 'connected' : 'needs_login',
      expiresAt: s?.expiresAtMs === undefined ? null : new Date(s.expiresAtMs).toISOString(),
      lastError: c.lastError,
    });
  }

  private update(name: string, change: (c: Stored) => Stored): Stored {
    const all = this.readAll();
    const i = all.findIndex((x) => x.name === name);
    const cur = all[i];
    if (cur === undefined) throw new CaptainError('not_found', `no connector ${name}`);
    const next = change(cur);
    all[i] = next;
    this.writeAll(all);
    return next;
  }

  list(): Connector[] {
    return this.readAll().map((c) => this.view(c));
  }

  add(p: {
    name: string;
    url: string;
    roles: Role[];
    autoApprove?: string[] | undefined;
    clientId?: string | undefined;
    scopes?: string[] | undefined;
  }): Connector {
    const all = this.readAll();
    if (all.some((c) => c.name === p.name)) {
      throw new CaptainError('conflict', `connector ${p.name} exists`);
    }
    const c: Stored = {
      name: p.name,
      url: p.url,
      roles: p.roles,
      autoApprove: p.autoApprove ?? [],
      ...(p.clientId === undefined ? {} : { clientId: p.clientId }),
      scopes: p.scopes ?? [],
      lastError: null,
    };
    this.writeAll([...all, c]);
    return this.view(c);
  }

  set(name: string, change: { roles?: Role[]; autoApprove?: string[] }): Connector {
    return this.view(
      this.update(name, (c) => ({
        ...c,
        roles: change.roles ?? c.roles,
        autoApprove: change.autoApprove ?? c.autoApprove,
      })),
    );
  }

  /**
   * Tools that run without asking, per connector. Empty by default: a connector signs in as the
   * person, so its write tools (create issue, edit page) would otherwise act as them unasked.
   */
  autoApproveFor(names: readonly string[]): Record<string, string[]> {
    const all = this.readAll();
    return Object.fromEntries(
      names.flatMap((n) => {
        const c = all.find((x) => x.name === n);
        return c === undefined || c.autoApprove.length === 0 ? [] : [[n, c.autoApprove]];
      }),
    );
  }

  remove(name: string): boolean {
    const all = this.readAll();
    if (!all.some((c) => c.name === name)) return false;
    this.writeAll(all.filter((c) => c.name !== name));
    rmSync(this.secretFile(name), { force: true });
    return true;
  }

  redirectUri(): string {
    const port = this.d.port();
    if (port === null) {
      throw new CaptainError(
        'daemon_unavailable',
        'connectors need the daemon web port for the sign-in redirect',
        'CAPTAIN_WEB_PORT is off or its port is taken; see the daemon log',
      );
    }
    return `http://127.0.0.1:${String(port)}/oauth/callback`;
  }

  /** Step 1: find the authorization server, register once, return the page to open. */
  async login(name: string): Promise<{ authorizeUrl: string; expiresAt: string }> {
    const c = this.get(name);
    const stored = this.readAll().find((x) => x.name === name);
    const redirectUri = this.redirectUri();
    let secret = this.readSecret(name);
    const manualId = stored?.clientId;
    if (
      secret?.redirectUri !== redirectUri ||
      (manualId !== undefined && secret.clientId !== manualId)
    ) {
      const as = await discover(c.url, this.fetch).catch((err: unknown) => {
        throw new CaptainError('validation', `cannot find how ${c.url} signs in: ${String(err)}`);
      });
      const client =
        manualId === undefined
          ? await register(as, redirectUri, this.fetch)
          : { clientId: manualId, ...this.manualClientSecret(name) };
      secret = { authServer: as, ...client, redirectUri };
      this.writeSecret(name, secret);
    }
    const { verifier, challenge } = pkce();
    const state = randomBytes(24).toString('base64url');
    const expiresAtMs = this.now() + LOGIN_TTL_MS;
    for (const [k, v] of this.pending) {
      if (v.expiresAtMs + LOGIN_KEEP_MS < this.now()) this.pending.delete(k);
    }
    this.pending.set(state, { name, verifier, expiresAtMs });
    // An old failure would read as `error` and stop the app from waiting for this sign-in.
    if (c.lastError !== null) this.update(name, (x) => ({ ...x, lastError: null }));
    return {
      authorizeUrl: authorizeUrl({
        as: secret.authServer,
        clientId: secret.clientId,
        redirectUri,
        challenge,
        state,
        resource: c.url,
        scopes: stored?.scopes ?? [],
      }),
      expiresAt: new Date(expiresAtMs).toISOString(),
    };
  }

  /**
   * Step 2 when the browser was on another device: its 127.0.0.1 is not this machine, so the
   * person pastes the address it landed on. The state ties it to a login started here.
   */
  async complete(pasted: string): Promise<Connector> {
    const u = URL.canParse(pasted.trim()) ? new URL(pasted.trim()) : null;
    if (u?.pathname !== '/oauth/callback') {
      throw new CaptainError('validation', 'paste the whole address, ending in /oauth/callback?…');
    }
    const state = u.searchParams.get('state') ?? '';
    const done = this.finished.get(state);
    // The browser reached the daemon itself (it was on this machine): nothing left to do.
    if (done !== undefined) {
      const c = this.list().find((x) => x.name === done);
      if (c !== undefined) return c;
    }
    const name = this.pending.get(state)?.name;
    const r = await this.callback(u.searchParams);
    if (r.status !== 200 || name === undefined) throw new CaptainError('validation', r.text);
    const c = this.list().find((x) => x.name === name);
    if (c === undefined) throw new CaptainError('not_found', `no connector ${name}`);
    return c;
  }

  /** Step 2: the browser comes back with a code. Returns the page text to show. */
  async callback(params: URLSearchParams): Promise<{ status: number; text: string }> {
    const state = params.get('state') ?? '';
    const p = this.pending.get(state);
    this.pending.delete(state);
    if (p === undefined) {
      this.d.log.warn('connector sign-in returned with an unknown state');
      return { status: 400, text: 'This sign-in link is unknown. Start again in Captain.' };
    }
    if (p.expiresAtMs < this.now()) {
      this.d.log.warn('connector sign-in returned after its link expired', { connector: p.name });
      this.update(p.name, (c) => ({ ...c, lastError: 'the sign-in link expired; sign in again' }));
      return {
        status: 400,
        text: `This sign-in link for ${p.name} expired. Start again in Captain.`,
      };
    }
    const error = params.get('error');
    if (error !== null) {
      this.update(p.name, (c) => ({ ...c, lastError: `sign-in refused: ${error}` }));
      return { status: 400, text: `Sign-in for ${p.name} was refused (${error}).` };
    }
    const code = params.get('code');
    const secret = this.readSecret(p.name);
    if (code === null || secret === null) return { status: 400, text: 'No code in the reply.' };
    try {
      const c = this.get(p.name);
      const tokens = await exchangeCode(secret, code, p.verifier, c.url, this.fetch, this.now());
      this.writeSecret(p.name, { ...secret, ...tokens });
      this.update(p.name, (x) => ({ ...x, lastError: null }));
      this.d.log.info('connector signed in', { connector: p.name });
      // Signed in is not the same as usable: Slack refuses apps without MCP access turned on.
      const refused = await this.handshake(c.url, tokens.accessToken ?? '');
      if (refused !== null) {
        this.d.log.warn('connector signed in but the server refused MCP', {
          connector: p.name,
          refused,
        });
        this.update(p.name, (x) => ({ ...x, lastError: refused }));
      }
      if (this.finished.size > 100) this.finished.clear();
      this.finished.set(state, p.name);
      return { status: 200, text: `${p.name} is connected. You can close this tab.` };
    } catch (err) {
      this.update(p.name, (x) => ({ ...x, lastError: String(err) }));
      return { status: 502, text: `Sign-in for ${p.name} failed: ${String(err)}` };
    }
  }

  /** An MCP initialize with the new token; the server's refusal as text, or null when it answered. */
  private async handshake(url: string, token: string): Promise<string | null> {
    try {
      const res = await this.fetch(url, {
        method: 'POST',
        headers: {
          Authorization: `Bearer ${token}`,
          'Content-Type': 'application/json',
          Accept: 'application/json, text/event-stream',
        },
        body: JSON.stringify({
          jsonrpc: '2.0',
          id: 1,
          method: 'initialize',
          params: {
            protocolVersion: '2025-06-18',
            capabilities: {},
            clientInfo: { name: 'captain', version: '0' },
          },
        }),
      });
      if (res.ok) {
        await res.body?.cancel();
        return null;
      }
      const text = (await res.text()).slice(0, 400).trim();
      return `signed in, but the server refused MCP (HTTP ${String(res.status)})${text === '' ? '' : `: ${text}`}`;
    } catch (err) {
      return `signed in, but the server could not be reached: ${String(err)}`;
    }
  }

  /** A usable access token, refreshed if it is about to expire. One refresh at a time. */
  async accessToken(name: string, force = false): Promise<string> {
    const s = this.readSecret(name);
    if (s?.accessToken === undefined) throw new Error('not signed in');
    const stale = s.expiresAtMs !== undefined && s.expiresAtMs - REFRESH_EARLY_MS < this.now();
    if (!stale && !force) return s.accessToken;
    const running = this.refreshing.get(name);
    if (running !== undefined) return running;
    const p = (async () => {
      const c = this.get(name);
      try {
        const tokens = await refresh(s, c.url, this.fetch, this.now());
        this.writeSecret(name, {
          ...s,
          ...tokens,
          refreshToken: tokens.refreshToken ?? s.refreshToken,
        });
        if (c.lastError !== null) this.update(name, (x) => ({ ...x, lastError: null }));
        return tokens.accessToken ?? '';
      } catch (err) {
        this.update(name, (x) => ({ ...x, lastError: `refresh failed: ${String(err)}` }));
        throw err;
      }
    })().finally(() => this.refreshing.delete(name));
    this.refreshing.set(name, p);
    return p;
  }

  /** mcpServers entries for a run of `role`: proxy URLs, authenticated with the run's own token. */
  serversFor(role: Role, runToken: string): Record<string, unknown> {
    const port = this.d.port();
    if (port === null) return {};
    const out: Record<string, unknown> = {};
    for (const c of this.list()) {
      // An error with tokens still goes in: its first good call through the proxy clears it.
      const s = this.readSecret(c.name);
      if (!c.roles.includes(role) || (s?.accessToken ?? s?.refreshToken) === undefined) continue;
      out[c.name] = {
        type: 'http',
        url: `http://127.0.0.1:${String(port)}/mcp/${c.name}`,
        headers: { Authorization: `Bearer ${runToken}` },
      };
    }
    return out;
  }

  /** The agents' side: `/mcp/<name>` on the loopback port. */
  async proxy(name: string, req: IncomingMessage, res: ServerResponse): Promise<void> {
    const deny = (status: number, msg: string) => {
      res.writeHead(status, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end(`${msg}\n`);
    };
    const bearer = /^Bearer (.+)$/.exec(req.headers.authorization ?? '')?.[1];
    const role = bearer === undefined ? null : this.d.runRole(bearer);
    if (role === null) {
      deny(401, 'unknown run');
      return;
    }
    const c = this.readAll().find((x) => x.name === name);
    if (c?.roles.includes(role) !== true) {
      deny(403, 'not for this role');
      return;
    }

    const body = await readBody(req);
    const send = async (token: string) => {
      const headers: Record<string, string> = { Authorization: `Bearer ${token}` };
      for (const h of FORWARD_REQUEST) {
        const v = req.headers[h];
        if (typeof v === 'string') headers[h] = v;
      }
      return this.fetch(c.url, {
        method: req.method ?? 'POST',
        headers,
        ...(body.length === 0 ? {} : { body: new Uint8Array(body) }),
      });
    };
    let upstream: Response;
    try {
      upstream = await send(await this.accessToken(name));
      // A token revoked or expired early: refresh once and retry.
      if (upstream.status === 401) upstream = await send(await this.accessToken(name, true));
    } catch (err) {
      this.d.log.warn('connector proxy failed', { connector: name, error: String(err) });
      deny(502, `connector ${name}: ${String(err)}`);
      return;
    }
    // The server took a call: whatever stopped it before (e.g. a setting turned on since) is gone.
    if (upstream.ok && c.lastError !== null) {
      this.update(name, (x) => ({ ...x, lastError: null }));
    }
    const out: Record<string, string> = {};
    for (const h of FORWARD_RESPONSE) {
      const v = upstream.headers.get(h);
      if (v !== null) out[h] = v;
    }
    res.writeHead(upstream.status, out);
    if (upstream.body === null) {
      res.end();
      return;
    }
    // Streamed: MCP answers with server-sent events that may stay open. pipeline, not pipe: a
    // remote that drops the stream (ECONNRESET) emits 'error', which unhandled kills the daemon.
    try {
      await pipeline(Readable.fromWeb(upstream.body as WebReadableStream), res);
    } catch (err) {
      // The agent hung up or the remote cut the stream: only this call is lost.
      this.d.log.warn('connector stream ended early', { connector: name, error: String(err) });
      res.destroy();
    }
  }
}

function atomicWrite(path: string, content: string): void {
  const tmp = `${path}.${String(process.pid)}.tmp`;
  writeFileSync(tmp, content, { mode: 0o600 });
  renameSync(tmp, path);
}

const MAX_BODY = 4 * 1024 * 1024;

async function readBody(req: IncomingMessage): Promise<Buffer> {
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of req) {
    const b = chunk as Buffer;
    size += b.length;
    if (size > MAX_BODY) throw new Error('request too large');
    chunks.push(b);
  }
  return Buffer.concat(chunks);
}
