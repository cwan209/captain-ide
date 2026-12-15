import { createHash, randomBytes } from 'node:crypto';
import { z } from 'zod';

/**
 * OAuth for remote MCP servers, as the MCP authorization spec lays it out: find the authorization
 * server from the resource (RFC 9728, then RFC 8414), register a public client (RFC 7591), sign in
 * with PKCE (S256), refresh with the refresh token. Everything the servers send is parsed; nothing
 * here touches disk.
 */

export type Fetch = (url: string, init?: RequestInit) => Promise<Response>;

const ResourceMetadataSchema = z.looseObject({
  authorization_servers: z.array(z.url()).min(1),
});

export const AuthServerMetadataSchema = z.looseObject({
  issuer: z.string(),
  authorization_endpoint: z.url(),
  token_endpoint: z.url(),
  registration_endpoint: z.url().optional(),
  code_challenge_methods_supported: z.array(z.string()).optional(),
});
export type AuthServerMetadata = z.infer<typeof AuthServerMetadataSchema>;

const RegistrationSchema = z.looseObject({
  client_id: z.string().min(1),
  client_secret: z.string().optional(),
});

export const TokenResponseSchema = z.looseObject({
  access_token: z.string().min(1),
  // Slack leaves it out on user tokens.
  token_type: z.string().default('bearer'),
  expires_in: z.number().positive().optional(),
  refresh_token: z.string().optional(),
  scope: z.string().optional(),
});

const SlackEnvelopeSchema = z.looseObject({
  ok: z.boolean().optional(),
  error: z.string().optional(),
  access_token: z.string().optional(),
  authed_user: z.looseObject({}).optional(),
});

/** What is kept per connector, in a 0600 file under ~/.captain/secrets. */
export const ConnectorSecretSchema = z.object({
  authServer: AuthServerMetadataSchema,
  clientId: z.string(),
  clientSecret: z.string().optional(),
  redirectUri: z.string(),
  accessToken: z.string().optional(),
  refreshToken: z.string().optional(),
  /** ms since epoch; absent: the server did not say. */
  expiresAtMs: z.number().optional(),
});
export type ConnectorSecret = z.infer<typeof ConnectorSecretSchema>;

async function json(res: Response, what: string): Promise<unknown> {
  if (!res.ok) throw new Error(`${what}: HTTP ${String(res.status)}`);
  return res.json() as Promise<unknown>;
}

/** `resource_metadata="…"` from a 401's WWW-Authenticate, if the server sent one. */
export function resourceMetadataUrl(header: string | null): string | undefined {
  if (header === null) return undefined;
  return /resource_metadata="([^"]+)"/.exec(header)?.[1];
}

function wellKnown(base: string, name: string): string {
  const u = new URL(base);
  const path = u.pathname === '/' ? '' : u.pathname.replace(/\/$/, '');
  return `${u.origin}/.well-known/${name}${path}`;
}

/** Where to sign in for this MCP server. */
export async function discover(mcpUrl: string, fetch: Fetch): Promise<AuthServerMetadata> {
  // An unauthenticated request should answer 401 with a pointer to the resource metadata.
  let metaUrl: string | undefined;
  try {
    const probe = await fetch(mcpUrl, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/json',
        Accept: 'application/json, text/event-stream',
      },
      body: JSON.stringify({ jsonrpc: '2.0', id: 0, method: 'ping' }),
    });
    metaUrl = resourceMetadataUrl(probe.headers.get('www-authenticate'));
  } catch {
    /* fall back to the well-known location */
  }
  let issuer: string;
  try {
    const meta = ResourceMetadataSchema.parse(
      await json(
        await fetch(metaUrl ?? wellKnown(mcpUrl, 'oauth-protected-resource')),
        'resource metadata',
      ),
    );
    issuer = meta.authorization_servers[0] ?? new URL(mcpUrl).origin;
  } catch {
    // Older servers: the MCP server's own origin is the authorization server.
    issuer = new URL(mcpUrl).origin;
  }
  for (const candidate of [
    wellKnown(issuer, 'oauth-authorization-server'),
    wellKnown(issuer, 'openid-configuration'),
  ]) {
    const res = await fetch(candidate).catch(() => null);
    if (res?.ok === true) return AuthServerMetadataSchema.parse(await res.json());
  }
  throw new Error(`no OAuth authorization server metadata for ${issuer}`);
}

export async function register(
  as: AuthServerMetadata,
  redirectUri: string,
  fetch: Fetch,
): Promise<{ clientId: string; clientSecret?: string }> {
  if (as.registration_endpoint === undefined) {
    throw new Error('the server does not allow dynamic client registration');
  }
  const res = await fetch(as.registration_endpoint, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      client_name: 'Captain',
      redirect_uris: [redirectUri],
      grant_types: ['authorization_code', 'refresh_token'],
      response_types: ['code'],
      token_endpoint_auth_method: 'none',
    }),
  });
  const r = RegistrationSchema.parse(await json(res, 'client registration'));
  return {
    clientId: r.client_id,
    ...(r.client_secret === undefined ? {} : { clientSecret: r.client_secret }),
  };
}

const b64url = (b: Buffer) => b.toString('base64url');

export function pkce(): { verifier: string; challenge: string } {
  const verifier = b64url(randomBytes(32));
  return { verifier, challenge: b64url(createHash('sha256').update(verifier).digest()) };
}

export function authorizeUrl(p: {
  as: AuthServerMetadata;
  clientId: string;
  redirectUri: string;
  challenge: string;
  state: string;
  resource: string;
  scopes?: readonly string[];
}): string {
  const u = new URL(p.as.authorization_endpoint);
  u.searchParams.set('response_type', 'code');
  u.searchParams.set('client_id', p.clientId);
  u.searchParams.set('redirect_uri', p.redirectUri);
  u.searchParams.set('code_challenge', p.challenge);
  u.searchParams.set('code_challenge_method', 'S256');
  u.searchParams.set('state', p.state);
  // RFC 8707: the token is for this MCP server and no other.
  u.searchParams.set('resource', p.resource);
  if (p.scopes !== undefined && p.scopes.length > 0)
    u.searchParams.set('scope', p.scopes.join(' '));
  return u.toString();
}

async function tokenRequest(
  secret: Pick<ConnectorSecret, 'authServer' | 'clientId' | 'clientSecret'>,
  body: Record<string, string>,
  fetch: Fetch,
  nowMs: number,
): Promise<Pick<ConnectorSecret, 'accessToken' | 'refreshToken' | 'expiresAtMs'>> {
  const form = new URLSearchParams({ ...body, client_id: secret.clientId });
  if (secret.clientSecret !== undefined) form.set('client_secret', secret.clientSecret);
  const res = await fetch(secret.authServer.token_endpoint, {
    method: 'POST',
    headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' },
    body: form.toString(),
  });
  const raw = await json(res, 'token request');
  // Slack answers 200 with {ok:false,error} on failure, and may nest a user token.
  const slack = SlackEnvelopeSchema.safeParse(raw);
  if (slack.success && slack.data.ok === false) {
    throw new Error(`token request: ${slack.data.error ?? 'refused'}`);
  }
  const t = TokenResponseSchema.parse(
    slack.success && slack.data.access_token === undefined && slack.data.authed_user !== undefined
      ? slack.data.authed_user
      : raw,
  );
  return {
    accessToken: t.access_token,
    ...(t.refresh_token === undefined ? {} : { refreshToken: t.refresh_token }),
    ...(t.expires_in === undefined ? {} : { expiresAtMs: nowMs + t.expires_in * 1000 }),
  };
}

export function exchangeCode(
  secret: ConnectorSecret,
  code: string,
  verifier: string,
  resource: string,
  fetch: Fetch,
  nowMs: number,
) {
  return tokenRequest(
    secret,
    {
      grant_type: 'authorization_code',
      code,
      code_verifier: verifier,
      redirect_uri: secret.redirectUri,
      resource,
    },
    fetch,
    nowMs,
  );
}

export function refresh(secret: ConnectorSecret, resource: string, fetch: Fetch, nowMs: number) {
  if (secret.refreshToken === undefined) throw new Error('no refresh token; sign in again');
  return tokenRequest(
    secret,
    { grant_type: 'refresh_token', refresh_token: secret.refreshToken, resource },
    fetch,
    nowMs,
  );
}
