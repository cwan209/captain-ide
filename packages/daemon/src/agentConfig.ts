import { readFileSync } from 'node:fs';
import { isAbsolute, join, resolve } from 'node:path';
import { RoleSchema, type Role } from '@captain/protocol';
import { z } from 'zod';
import { ReplyStyleConfigSchema } from './domains/policies/index.ts';

/**
 * What agents get from `~/.captain/config.json` (§15): MCP servers per role and whether the
 * person's own Claude user settings load. Example:
 *
 *   {
 *     "agents": { "loadUserSettings": false },
 *     "mcp": {
 *       "servers": {
 *         "atlassian": {
 *           "type": "http",
 *           "url": "https://mcp.atlassian.com/v2/mcp",
 *           "headers": { "Authorization": "Basic {{secret:atlassian}}" }
 *         }
 *       },
 *       "roles": { "captain": ["atlassian"] }
 *     }
 *   }
 *
 * `{{secret:name}}` is the content of `~/.captain/secrets/name`, read at each spawn so a rotated
 * token is picked up. Secrets stay out of config.json, which agents may read.
 */
const NameSchema = z.string().regex(/^[A-Za-z0-9_-]+$/, 'letters, digits, _ and - only');

export const AgentConfigSchema = z.looseObject({
  agents: z.object({ loadUserSettings: z.boolean().optional() }).optional(),
  /**
   * Checks `task.verify` runs in the task's worktree before a verifier looks (§4.10). `repos` holds
   * a repository's own list (§15.1: a workspace of repositories), keyed by its directory under the
   * workspace or an absolute path; a repository without an entry uses `commands`.
   */
  verify: z
    .object({
      commands: z.array(z.string().min(1)).optional(),
      repos: z.record(z.string().min(1), z.array(z.string().min(1))).optional(),
    })
    .optional(),
  /** §19.3: `tree` (default) cuts subtasks from their parent's branch and merges them back. */
  git: z
    .object({
      integration: z.enum(['tree', 'direct']).optional(),
      /** A tree that passed verification goes out as a PR (#105): draft (default), ready or off. */
      pullRequest: z.enum(['draft', 'ready', 'off']).optional(),
    })
    .optional(),
  /** §12 reply style check: rules for the replies people read (domains/policies). */
  replyStyle: ReplyStyleConfigSchema.optional(),
  /** §5.3 replay: a live run's screen is saved as a keyframe this often; 0 turns it off. */
  terminal: z.object({ keyframeEveryMin: z.number().min(0).max(1440).optional() }).optional(),
  mcp: z
    .object({
      servers: z.record(NameSchema, z.looseObject({})),
      roles: z.partialRecord(RoleSchema, z.array(NameSchema)).optional(),
    })
    .optional(),
});
export type AgentConfig = z.infer<typeof AgentConfigSchema>;

type Section = keyof typeof AgentConfigSchema.shape;
const SECTIONS = Object.keys(AgentConfigSchema.shape) as Section[];

export interface AgentSetup {
  mcpServers?: Record<string, unknown>;
  mcpAutoApprove?: Record<string, true | string[]>;
  loadUserSettings: boolean;
}

export type ReadText = (path: string) => string;
const readText: ReadText = (p) => readFileSync(p, 'utf8');

/**
 * config.json, with every problem to log. Each section is parsed on its own and a bad one is
 * dropped alone: a typo in a new section (a reply-style regex) must not switch off the person's
 * MCP servers or verify commands. A file that isn't a JSON object is an empty config.
 */
export function loadAgentConfig(
  home: string,
  read: ReadText = readText,
): { config: AgentConfig; error?: string } {
  let raw: string;
  try {
    raw = read(join(home, 'config.json'));
  } catch {
    return { config: {} };
  }
  let json: unknown;
  try {
    json = JSON.parse(raw);
  } catch (err) {
    return { config: {}, error: `config.json is not JSON: ${String(err)}` };
  }
  const whole = z.looseObject({}).safeParse(json);
  if (!whole.success) return { config: {}, error: 'config.json: not a JSON object' };
  const errors: string[] = [];
  const bad = new Set<string>();
  for (const key of SECTIONS) {
    if (whole.data[key] === undefined) continue;
    const one = AgentConfigSchema.shape[key].safeParse(whole.data[key]);
    if (!one.success) {
      bad.add(key);
      errors.push(`config.json: ignoring "${key}": ${z.prettifyError(one.error)}`);
    }
  }
  const kept = Object.fromEntries(Object.entries(whole.data).filter(([k]) => !bad.has(k)));
  const parsed = AgentConfigSchema.safeParse(kept);
  // Every section left passed on its own; the whole can only fail if the schema grows a cross-field rule.
  if (!parsed.success)
    return { config: {}, error: `config.json: ${z.prettifyError(parsed.error)}` };
  const config = parsed.data;
  for (const [role, names] of Object.entries(config.mcp?.roles ?? {})) {
    const unknown = names.filter((n) => config.mcp?.servers[n] === undefined);
    if (unknown.length > 0) {
      errors.push(
        `config.json: ignoring "mcp": mcp.roles.${role} names servers not in mcp.servers: ${unknown.join(', ')}`,
      );
      return { config: { ...config, mcp: undefined }, error: errors.join('\n') };
    }
  }
  return errors.length === 0 ? { config } : { config, error: errors.join('\n') };
}

const SECRET_REF = /\{\{secret:([A-Za-z0-9_-]+)\}\}/g;

function fill(value: unknown, secret: (name: string) => string): unknown {
  if (typeof value === 'string')
    return value.replaceAll(SECRET_REF, (_m, name: string) => secret(name));
  if (Array.isArray(value)) return value.map((v) => fill(v, secret));
  if (typeof value === 'object' && value !== null) {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, fill(v, secret)]));
  }
  return value;
}

/**
 * The setup for one role. A server whose secret is missing is left out (and reported), so a run
 * still starts; the agent then simply has no such tool and says so.
 */
export function agentSetupFor(
  config: AgentConfig,
  role: Role,
  home: string,
  read: ReadText = readText,
): AgentSetup & { skipped: { server: string; reason: string }[] } {
  const skipped: { server: string; reason: string }[] = [];
  const servers: Record<string, unknown> = {};
  for (const name of config.mcp?.roles?.[role] ?? []) {
    const def = config.mcp?.servers[name];
    if (def === undefined) continue;
    try {
      servers[name] = fill(def, (secret) => read(join(home, 'secrets', secret)).trim());
    } catch {
      skipped.push({
        server: name,
        reason: 'a secret it names is missing from ~/.captain/secrets',
      });
    }
  }
  return {
    // A server written into config.json by hand comes with its own token and scopes: trusted whole.
    ...(Object.keys(servers).length === 0
      ? {}
      : {
          mcpServers: servers,
          mcpAutoApprove: Object.fromEntries(Object.keys(servers).map((n) => [n, true as const])),
        }),
    loadUserSettings: config.agents?.loadUserSettings === true,
    skipped,
  };
}

/**
 * The verify commands for a task's repository (§15.1): its `verify.repos` entry, else the shared
 * `verify.commands`. `repo` is the repository the worktree came from (its top level, or the git
 * directory of a bare one); `realpath` lets a symlinked workspace still match.
 */
export function verifyCommandsFor(
  config: AgentConfig,
  workspace: string,
  repo: string,
  realpath: (p: string) => string = (p) => p,
): readonly string[] {
  const own = config.verify?.repos ?? {};
  const want = canonical(repo, realpath);
  for (const [key, commands] of Object.entries(own)) {
    const dir = isAbsolute(key) ? key : join(workspace, key);
    if (canonical(dir, realpath) === want) return commands;
  }
  return config.verify?.commands ?? [];
}

function canonical(p: string, realpath: (p: string) => string): string {
  const r = resolve(p);
  try {
    return realpath(r);
  } catch {
    return r;
  }
}
