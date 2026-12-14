import type { AgentEvent, Role, Run, RunState, Confidence } from '@captain/protocol';

/**
 * Adapter interface, v0 (TECH_DESIGN §8.1), revised after the M0 spike (docs/spikes/M0.md §11).
 * Adapters only translate: how to launch, how to encode a message, how to read signals. The daemon
 * Supervisor owns the processes and must uphold these rules for every adapter:
 *
 * - One live process per sessionRef. Claude lets two processes resume the same session silently,
 *   and both then write the transcript; the Supervisor is the only lock.
 * - Spawn with exactly LaunchPlan.env. Never inherit the daemon's environment: inherited
 *   CLAUDE_CODE_* variables change the agent's behaviour.
 * - Satisfy every precondition before spawning, or raise an ask instead of spawning.
 * - A long-lived headless run that exits with code 1 after its stdin was closed ended normally.
 * - Use the per-run inbox path from LaunchPlan; never scan the agent's own socket registry.
 *
 * Not frozen until issue #10.
 */

export interface RunPolicy {
  /** Tool allow-list (`--tools`); undefined = adapter default. Captain gets a read-only set (§11). */
  allowedTools?: readonly string[];
  disallowedTools?: readonly string[];
  /** Bash permission rules, e.g. `Bash(cap:*)`. */
  allowRules?: readonly string[];
  denyRules?: readonly string[];
  permissionMode?: 'default' | 'acceptEdits' | 'dontAsk' | 'plan';
  /** Headless runs only. */
  maxBudgetUsd?: number;
  maxTurns?: number;
}

export interface SpawnSpec {
  runId: Run['id'];
  role: Role;
  /** First message. */
  brief: string;
  model: string;
  effort?: string;
  cwd: string;
  /** Continue `sessionRef` instead of starting it. */
  resume?: { note?: string };
  policy: RunPolicy;
  /** Path of the `cap` binary to call from hooks (same build as the daemon). */
  capPath: string;
  /** Directory the adapter may write per-run files into (settings, role prompt, inbox socket). */
  runDir: string;
  /** Pre-allocated session id (a fresh UUID, or the one being resumed). */
  sessionRef: string;
}

export interface LaunchPlan {
  /**
   * `pty`: interactive TUI. `headless`: pipes + structured stream (Captain, verifier).
   * No `bg` kind: `claude --bg` ignores --session-id and forks on resume (spike §1).
   */
  kind: 'pty' | 'headless';
  file: string;
  /** For Claude, the prompt follows a literal `--`: variadic flags like --allowedTools swallow it otherwise. */
  args: readonly string[];
  /** The complete environment (allow-listed + CAPTAIN_*). Not merged over the daemon's. */
  env: Readonly<Record<string, string>>;
  cwd: string;
  /** Always allocated up front (Claude: --session-id works for both pty and -p). */
  sessionRef: string;
  /** Per-run message socket the agent listens on (Claude: --messaging-socket-path). */
  inboxPath?: string;
  /** Files to write before spawning, e.g. the per-run settings with hooks. */
  setupFiles: readonly { path: string; content: string; mode?: number }[];
  /** What the Supervisor must ensure before spawning. */
  preconditions: readonly Precondition[];
}

/**
 * workspace_trust: Claude shows a trust dialog for every new directory (each worktree), and its
 * default choice exits. How the Supervisor satisfies it is an open decision (spike §8).
 */
export interface WorkspaceTrustPrecondition {
  kind: 'workspace_trust';
  path: string;
}
export type Precondition = WorkspaceTrustPrecondition;

/** Claude's cross-session inbox frame, one JSON line on the inbox socket. */
export interface InboxFrame {
  type: 'user';
  session_id: string;
  message: { role: 'user'; content: string };
  msg_id: string;
  priority?: 'now' | 'next' | 'later';
}

/**
 * How to deliver text, an interrupt or an exit request. Preferred: `socket` (interactive runs) and
 * `stdin` (long-lived headless runs). `pty` is only for take-over and as a last resort, and only at an
 * empty input prompt.
 */
export type SendAction =
  | { via: 'socket'; path: string; frame: InboxFrame }
  /** One JSON line, e.g. a user message or `{type:'control_request', request:{subtype:'interrupt'}}`. */
  | { via: 'stdin'; line: unknown }
  | { via: 'pty'; bytes: string; requireInputPrompt: true };

/** Read-only view of the daemon's headless terminal for one run. */
export interface ScreenProbe {
  lines: readonly string[];
  cursor: { row: number; col: number };
  cols: number;
  rows: number;
}

export interface StatusReading {
  state: RunState;
  confidence: Confidence;
  reason: string;
}

/** A raw native signal: a hook payload or one stream-json line. */
export interface RawSignal {
  source: 'hook' | 'stream';
  /** Hook event name (`Stop`, `PostToolUse`…) or stream event type. */
  name: string;
  data: unknown;
}

export interface AdapterCapabilities {
  resume: boolean;
  signals: 'hooks' | 'stream' | 'heuristic';
  /** Can restrict tools: Captain's "coordinate, don't implement" relies on it (§12). */
  toolAllowList: boolean;
  /** `decide`: needs_approval can be answered from outside (PermissionRequest hook). */
  approvals: 'notify' | 'decide';
  headless: boolean;
}

/**
 * Claude Code notes from the spike: per-run settings must set `"crossSessionInbound": "accept"` or
 * inbox messages wait for approval; and the role prompt must say that inbox messages are relayed by
 * Captain, or the model treats them as a peer's and refuses. That prompt must also say inbox messages
 * never grant permissions.
 */
export interface Adapter {
  readonly id: string;
  readonly capabilities: AdapterCapabilities;
  plan(spec: SpawnSpec): LaunchPlan;
  discoverSession?(run: Run): Promise<string | null>;
  /** msgId lets the daemon match the resulting user_input event to the delivery. */
  send(run: Run, text: string, msgId: string): SendAction;
  interrupt(run: Run): SendAction | null;
  /** Ways to end the session, tried in order before signals. */
  exit(run: Run): readonly SendAction[];
  /** The single entry for native signals → neutral events. Must not throw on unknown input. */
  translate(raw: RawSignal, run: Run): readonly AgentEvent[];
  /** Required: pty delivery only happens at an empty input prompt (§6.2). */
  isAtInputPrompt(screen: ScreenProbe): boolean;
  /** Only for adapters without certain signals. */
  guessStatus?(run: Run, screen: ScreenProbe): StatusReading;
}
