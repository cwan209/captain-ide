import { z } from 'zod';
import { TimestampSchema } from '../common.ts';
import { RoleSchema } from '../enums.ts';
import { USER_ONLY } from '../permissions.ts';
import { defineMethods, method } from './define.ts';

/** A plain string to the CLI (z.url() isn't one); protocol has no URL global, so a pattern. */
const HttpsUrlSchema = z
  .string()
  .max(2000)
  .regex(/^https:\/\/[^\s/?#]+[^\s]*$/, 'an https URL');

/** An MCP tool name as the server lists it, without the `mcp__<connector>__` prefix. */
const ToolNameSchema = z.string().regex(/^[A-Za-z0-9_-]{1,64}$/, 'a tool name');

export const ConnectorNameSchema = z
  .string()
  .regex(/^[a-z][a-z0-9-]{0,31}$/, 'lowercase letters, digits and -, starting with a letter');

/**
 * An MCP server the daemon signs in to with OAuth for the agents (§15). Agents reach it only
 * through the daemon's proxy, which adds a fresh token; they never see one.
 */
export const ConnectorSchema = z.object({
  name: ConnectorNameSchema,
  url: z.string(),
  /** Roles whose runs get this connector's tools. */
  roles: z.array(RoleSchema),
  /**
   * Tools that run without asking. Every other tool asks each time (Needs you): the connector acts
   * as the person, so a write would otherwise go out in their name unasked.
   */
  autoApprove: z.array(z.string()),
  state: z.enum(['needs_login', 'connected', 'error']),
  /** When the current access token expires; null when there is none or it doesn't say. */
  expiresAt: TimestampSchema.nullable(),
  lastError: z.string().nullable(),
});
export type Connector = z.infer<typeof ConnectorSchema>;

export const connectorMethods = defineMethods('connector', {
  list: method({
    summary: 'MCP connectors and whether they are signed in.',
    params: z.object({}),
    result: z.object({ items: z.array(ConnectorSchema) }),
    mutates: false,
    perm: USER_ONLY,
    cli: { examples: ['capi connector list --json'] },
  }),

  add: method({
    summary:
      'Add an MCP server that signs in with OAuth. Then `connector login` opens the sign-in page.',
    params: z.object({
      name: ConnectorNameSchema,
      url: HttpsUrlSchema,
      roles: z.array(RoleSchema).min(1).default(['captain']),
      autoApprove: z.array(ToolNameSchema).max(200).optional(),
      /**
       * For a server without dynamic registration (Slack): the app's client id. Its secret goes
       * in ~/.captain/secrets/connectors/<name>.client-secret, never through this call.
       */
      clientId: z
        .string()
        .regex(/^[A-Za-z0-9._-]{1,200}$/)
        .optional(),
      /** OAuth scopes to ask for; the server's default when absent. */
      scopes: z
        .array(z.string().regex(/^[A-Za-z0-9:._/-]{1,100}$/))
        .max(100)
        .optional(),
    }),
    result: z.object({ connector: ConnectorSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['name', 'url'],
      examples: [
        'capi connector add atlassian https://mcp.atlassian.com/v2/mcp',
        'capi connector add slack https://mcp.slack.com/mcp --client-id 123.456 --scopes channels:history --scopes search:read.public',
      ],
    },
  }),

  login: method({
    summary:
      'Start the OAuth sign-in: returns the page to open. The browser comes back to the daemon, which stores the token.',
    params: z.object({ name: ConnectorNameSchema }),
    result: z.object({ authorizeUrl: z.string(), expiresAt: TimestampSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: { positional: ['name'], examples: ['capi connector login atlassian'] },
  }),

  complete: method({
    summary:
      'Finish a sign-in done on another device: paste the address the browser landed on (127.0.0.1/oauth/callback?code=…).',
    params: z.object({ url: z.string().max(8000) }),
    result: z.object({ connector: ConnectorSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['url'],
      examples: ["capi connector complete 'http://127.0.0.1:4811/oauth/callback?code=…&state=…'"],
    },
  }),

  set: method({
    summary: "Change which roles get a connector's tools, and which tools run without asking.",
    params: z.object({
      name: ConnectorNameSchema,
      roles: z.array(RoleSchema).optional(),
      autoApprove: z.array(ToolNameSchema).max(200).optional(),
    }),
    result: z.object({ connector: ConnectorSchema }),
    mutates: true,
    perm: USER_ONLY,
    cli: {
      positional: ['name'],
      examples: [
        'capi connector set atlassian --roles captain,leader',
        'capi connector set atlassian --auto-approve searchJiraIssuesUsingJql --auto-approve getJiraIssue',
      ],
    },
  }),

  remove: method({
    summary: 'Remove a connector and forget its tokens. Signing in again needs the person.',
    params: z.object({ name: ConnectorNameSchema }),
    result: z.object({ removed: z.boolean() }),
    mutates: true,
    // Agents lose its tools mid-run, and only the person can sign in again: same bar as source.remove.
    destructive: true,
    perm: USER_ONLY,
    cli: { positional: ['name'], examples: ['capi connector remove atlassian --yes'] },
  }),
});
