/**
 * The per-run settings file passed with `--settings`. Claude merges hooks across all settings
 * layers (spike §5), so this adds Captain's hooks without touching the user's own files.
 */

/** Hooks Captain listens to (§8.2). Each one runs `capi hook <event>` with the payload on stdin. */
export const HOOK_EVENTS = [
  'SessionStart',
  'UserPromptSubmit',
  'PostToolUse',
  // A failed tool call fires this instead of PostToolUse (recorded from Claude Code 2.1.347).
  'PostToolUseFailure',
  'PermissionRequest',
  'Notification',
  'Stop',
  'StopFailure',
  'Interrupt',
  'SessionEnd',
] as const;
export type HookEvent = (typeof HOOK_EVENTS)[number];

const TOOL_EVENTS: ReadonlySet<HookEvent> = new Set([
  'PostToolUse',
  'PostToolUseFailure',
  'PermissionRequest',
]);

/** `capi hook` gives up after 1 s and spools; the agent-side timeout is only a backstop. */
const HOOK_TIMEOUT_S = 5;
/**
 * PermissionRequest holds the hook open while the person decides in Captain (§8.2). Claude shows
 * its own dialog alongside from the start (Mac mini 12/15), so a long wait costs nothing, and only
 * while the hook is open can Needs you answer: with a 5 min wait, y on a card a few minutes later
 * failed with "no longer waiting" while the dialog still sat in the terminal (Mac mini 12/17). The
 * daemon gives up a minute before this, so the ask turns into "answer it in the terminal" rather
 * than being cut off.
 */
export const PERMISSION_HOOK_TIMEOUT_S = 24 * 60 * 60;

/** POSIX single-quote: hook commands run through a shell, and the capi CLI may live under a path with spaces. */
export function shellQuote(s: string): string {
  return `'${s.replaceAll("'", `'\\''`)}'`;
}

import type { SandboxSpec } from '../types.ts';
import { buildSandbox, type ClaudeSandboxSettings } from './sandbox.ts';

export interface ClaudeSettings extends Partial<ClaudeSandboxSettings> {
  hooks: Record<
    string,
    { matcher?: string; hooks: { type: 'command'; command: string; timeout: number }[] }[]
  >;
  statusLine: { type: 'command'; command: string };
  crossSessionInbound: 'accept';
  disableClaudeAiConnectors?: true;
}

export function buildSettings(
  capPath: string,
  sandbox?: SandboxSpec,
  opts: { claudeAiConnectors?: boolean } = {},
): ClaudeSettings {
  const cap = shellQuote(capPath);
  const hooks: ClaudeSettings['hooks'] = {};
  for (const event of HOOK_EVENTS) {
    hooks[event] = [
      {
        ...(TOOL_EVENTS.has(event) ? { matcher: '*' } : {}),
        hooks: [
          {
            type: 'command',
            command: `${cap} hook ${event}`,
            timeout: event === 'PermissionRequest' ? PERMISSION_HOOK_TIMEOUT_S : HOOK_TIMEOUT_S,
          },
        ],
      },
    ];
  }
  // Bash runs without asking inside the sandbox (allow rule `Bash`), and that rule would approve a
  // retry outside it as well. Luke 12/16: such a retry asks him instead. The hook sends it to
  // Needs you like any permission request and answers with his decision.
  if (sandbox !== undefined && sandbox.allowEscape !== false) {
    hooks['PreToolUse'] = [
      {
        matcher: 'Bash',
        hooks: [
          {
            type: 'command',
            command: `${cap} hook PreToolUse`,
            timeout: PERMISSION_HOOK_TIMEOUT_S,
          },
        ],
      },
    ];
  }
  return {
    hooks,
    // Only one statusLine exists; `capi hook statusline` runs the user's own one and prints its output.
    statusLine: { type: 'command', command: `${cap} hook statusline` },
    // Default is `hold` (ask a person). Without this, Captain's messages wait forever (spike §2).
    crossSessionInbound: 'accept',
    // The person's claude.ai connectors (Gmail, Drive, Notion…) are not for agents: on the Mac mini
    // (12/16) a leader started with 158 of their tool definitions, ~160k tokens, before doing
    // anything. Agents get only the MCP servers Captain gives them (--mcp-config). Captain itself
    // keeps them: it talks to the person, who may point it at their own connectors.
    ...(opts.claudeAiConnectors === true ? {} : { disableClaudeAiConnectors: true as const }),
    ...(sandbox === undefined ? {} : buildSandbox(sandbox)),
  };
}
