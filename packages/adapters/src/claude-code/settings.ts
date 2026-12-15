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
 * PermissionRequest holds the hook open while the person decides in Captain (§8.2). The daemon
 * stops waiting well before this, so Claude falls back to its own dialog rather than to a hook
 * timeout.
 */
export const PERMISSION_HOOK_TIMEOUT_S = 600;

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
}

export function buildSettings(capPath: string, sandbox?: SandboxSpec): ClaudeSettings {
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
  return {
    hooks,
    // Only one statusLine exists; `capi hook statusline` runs the user's own one and prints its output.
    statusLine: { type: 'command', command: `${cap} hook statusline` },
    // Default is `hold` (ask a person). Without this, Captain's messages wait forever (spike §2).
    crossSessionInbound: 'accept',
    ...(sandbox === undefined ? {} : buildSandbox(sandbox)),
  };
}
