import type { LaunchPlan, Precondition, SpawnSpec } from '../types.ts';
import { rolePrompt, taskLanguage } from './role-prompt.ts';
import { buildSettings } from './settings.ts';

/**
 * Variables copied from the daemon's environment. Everything else is dropped: a daemon started from
 * inside another Claude session carries CLAUDE_CODE_* variables that change the child's behaviour,
 * and some (DISABLE_TELEMETRY, DO_NOT_TRACK…) switch off the inbox socket (spike §2, §9).
 */
export const ENV_ALLOWLIST = [
  'HOME',
  'USER',
  'LOGNAME',
  'SHELL',
  'PATH',
  'LANG',
  'LC_ALL',
  'LC_CTYPE',
  'TMPDIR',
] as const;

/** Unix socket paths are limited to 104 bytes on macOS (108 on Linux). */
export const MAX_SOCKET_PATH = 103;

function dirname(path: string): string {
  const i = path.lastIndexOf('/');
  return i <= 0 ? '/' : path.slice(0, i);
}

export function buildEnv(spec: SpawnSpec, kind: LaunchPlan['kind']): Record<string, string> {
  const env: Record<string, string> = {};
  for (const key of ENV_ALLOWLIST) {
    const value = spec.hostEnv[key];
    if (value !== undefined && value !== '') env[key] = value;
  }
  // Agents call `capi`; the daemon's own copy comes first so agent and daemon never differ (§7.7).
  const capDir = dirname(spec.capPath);
  env['PATH'] = env['PATH'] === undefined ? capDir : `${capDir}:${env['PATH']}`;
  // Belt and braces with disableClaudeAiConnectors in --settings: the person's claude.ai
  // connectors never reach an agent (Captain keeps them).
  if (spec.role !== 'captain') env['ENABLE_CLAUDEAI_MCP_SERVERS'] = 'false';
  const agentSock = spec.sandbox?.sshAgentSocket;
  if (agentSock !== undefined) env['SSH_AUTH_SOCK'] = agentSock;
  if (kind === 'pty') {
    env['TERM'] = 'xterm-256color';
    env['COLORTERM'] = 'truecolor';
  }
  return { ...env, ...spec.captainEnv };
}

export function plan(spec: SpawnSpec): LaunchPlan {
  const kind: LaunchPlan['kind'] =
    spec.interactive !== true && (spec.role === 'captain' || spec.role === 'verifier')
      ? 'headless'
      : 'pty';
  const settingsPath = `${spec.runDir}/claude-settings.json`;
  const mcpPath = `${spec.runDir}/mcp.json`;
  const mcpServers = spec.policy.mcpServers ?? {};
  const mcpNames = Object.keys(mcpServers);
  const inboxPath = `${spec.runDir}/inbox.sock`;
  if (inboxPath.length > MAX_SOCKET_PATH) {
    throw new Error(
      `inbox socket path is ${inboxPath.length} bytes, over the ${MAX_SOCKET_PATH}-byte limit: ${inboxPath}`,
    );
  }

  const args: string[] = [];
  if (kind === 'headless') {
    // stream-json output requires --verbose in print mode.
    args.push('-p', '--input-format', 'stream-json', '--output-format', 'stream-json', '--verbose');
  }
  // A resume keeps the session id; a fresh run pre-allocates it so hooks can be matched at once.
  if (spec.resume === undefined) args.push('--session-id', spec.sessionRef);
  else args.push('--resume', spec.sessionRef);
  args.push('--model', spec.model);
  if (spec.effort !== undefined) args.push('--effort', spec.effort);
  args.push('--settings', settingsPath);
  args.push('--messaging-socket-path', inboxPath);
  // On resume Claude reuses the system prompt recorded at the first request (§8.2).
  if (spec.resume === undefined) {
    const extra = spec.policy.appendPrompt;
    const prompt = rolePrompt(
      spec.role,
      spec.place,
      taskLanguage(spec.brief),
      spec.policy.replyLanguage,
    );
    args.push('--append-system-prompt', extra === undefined ? prompt : `${prompt}\n\n${extra}`);
  }

  const p = spec.policy;
  // --tools limits which tools exist; --allowedTools only pre-approves. Allowing `Bash` outright
  // would let Captain run anything, so the Bash limit is a rule like `Bash(capi:*)` (§11).
  // One comma-separated value, the form Claude documents for --tools.
  if (p.allowedTools !== undefined) args.push('--tools', p.allowedTools.join(','));
  // MCP tools run without asking only where the daemon says so; everything else asks (Needs you).
  const mcpAllow = mcpNames.flatMap((n) => {
    const a = p.mcpAutoApprove?.[n];
    if (a === undefined) return [];
    return a === true ? [`mcp__${n}`] : a.map((t) => `mcp__${n}__${t}`);
  });
  const allowRules = [...(p.allowRules ?? []), ...mcpAllow];
  if (allowRules.length > 0) args.push('--allowedTools', ...allowRules);
  const deny = [...(p.disallowedTools ?? []), ...(p.denyRules ?? [])];
  if (deny.length > 0) args.push('--disallowedTools', ...deny);
  // Always explicit: Claude's own default moved to auto mode in 2.1.348 (Mac mini, 12/16), where a
  // classifier decides instead of the person and nothing reaches Needs you. acceptEdits lets an
  // agent edit inside its worktree without asking; anything beyond that asks, and asks land in
  // Needs you through the PermissionRequest hook.
  args.push('--permission-mode', p.permissionMode ?? 'acceptEdits');
  if (mcpNames.length > 0) args.push(`--mcp-config=${mcpPath}`);
  // Strict: only the servers in --mcp-config (none when there are none), never the person's own.
  // On by default for every role: --setting-sources alone still let Luke's plugin MCP servers into
  // agents (~6 KB a request, Mac mini 12/17), and strict also skips servers that plugins bring
  // (checked on Claude Code 2.1.351: plugins load, their MCP servers don't).
  if (p.noUserMcp !== false) args.push('--strict-mcp-config');
  if (p.loadUserSettings !== true) args.push('--setting-sources', 'project,local');
  if (kind === 'headless') {
    if (p.maxBudgetUsd !== undefined) args.push('--max-budget-usd', String(p.maxBudgetUsd));
    if (p.maxTurns !== undefined) args.push('--max-turns', String(p.maxTurns));
  }

  const firstMessage = spec.resume === undefined ? spec.brief : (spec.resume.note ?? spec.brief);
  let stdinLines: unknown[] | undefined;
  if (firstMessage === '') {
    // No first message: a TUI waits at its prompt, a stream-json session waits on stdin.
  } else if (kind === 'pty') {
    // Variadic flags (--allowedTools) swallow a trailing prompt unless `--` ends the options (spike §4).
    args.push('--', firstMessage);
  } else {
    stdinLines = [userLine(firstMessage)];
  }

  // `-p` skips the trust dialog, so only interactive runs need the directory trusted (spike §8).
  const preconditions: Precondition[] =
    kind === 'pty' ? [{ kind: 'workspace_trust', path: spec.cwd }] : [];

  // The MCP file holds tokens: closed to the agent's Bash and Read like Captain's own secrets.
  const sandbox =
    spec.sandbox === undefined
      ? undefined
      : {
          ...spec.sandbox,
          ...(mcpNames.length === 0
            ? {}
            : { secretFiles: [...(spec.sandbox.secretFiles ?? []), mcpPath] }),
          ...(p.sandboxEscape === false ? { allowEscape: false } : {}),
          ...(p.sandboxAutoAllow === false ? { autoAllow: false } : {}),
          ...(p.readOnlyCwd === true ? { readOnlyDirs: [spec.cwd] } : {}),
          ...(p.localBinding === true ? { allowLocalBinding: true } : {}),
        };

  return {
    kind,
    file: spec.agentPath ?? 'claude',
    args,
    env: buildEnv(spec, kind),
    cwd: spec.cwd,
    sessionRef: spec.sessionRef,
    inboxPath,
    ...(stdinLines === undefined ? {} : { stdinLines }),
    ...(firstMessage === '' ? { idleAtStart: true } : {}),
    setupFiles: [
      {
        path: settingsPath,
        content: `${JSON.stringify(buildSettings(spec.capPath, sandbox, { claudeAiConnectors: spec.role === 'captain' }), null, 2)}\n`,
        mode: 0o600,
      },
      ...(mcpNames.length === 0
        ? []
        : [
            {
              path: mcpPath,
              content: `${JSON.stringify({ mcpServers }, null, 2)}\n`,
              mode: 0o600,
            },
          ]),
    ],
    preconditions,
  };
}

/** One user message on a stream-json stdin. */
export function userLine(text: string): unknown {
  return { type: 'user', message: { role: 'user', content: text } };
}
