import type { AgentEvent, Role, Run, RunState, Confidence } from '@captain/protocol';

/**
 * Adapter interface, v0 (TECH_DESIGN §8.1). Adapters only translate: how to launch, how to encode a
 * message, how to read signals. The daemon Supervisor owns the processes.
 *
 * Not frozen: the M0 spike decides whether Claude Code's own background sessions (`claude --bg`)
 * take over process lifecycle, which would add a LaunchPlan kind, and whether the session message
 * socket replaces pty paste for delivery.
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
  resume?: { sessionRef: string; note?: string };
  policy: RunPolicy;
  /** Path of the `cap` binary to call from hooks (same build as the daemon). */
  capPath: string;
  /** Directory the adapter may write per-run files into (settings, role prompt). */
  runDir: string;
}

export interface LaunchPlan {
  /** `pty`: interactive TUI. `headless`: pipes + structured stream (Captain, verifier). */
  kind: 'pty' | 'headless';
  file: string;
  args: readonly string[];
  /** Merged over the daemon's env; CAPTAIN_* variables are added by the Supervisor. */
  env: Readonly<Record<string, string>>;
  /** Known up front when the agent accepts one (Claude: --session-id); else use discoverSession. */
  sessionRef?: string;
  /** Files to write before spawning, e.g. the per-run settings with hooks. */
  setupFiles: readonly { path: string; content: string; mode?: number }[];
}

/** How to deliver text or an exit request; not every agent has only a pty. */
export type SendAction =
  | { via: 'pty'; bytes: string; requireInputPrompt: true }
  | { via: 'stdin'; line: string }
  | { via: 'socket'; path: string; payload: unknown };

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

export interface Adapter {
  readonly id: string;
  readonly capabilities: AdapterCapabilities;
  plan(spec: SpawnSpec): LaunchPlan;
  discoverSession?(run: Run): Promise<string | null>;
  send(run: Run, text: string): SendAction;
  /** Ways to end the session, tried in order before signals. */
  exit(run: Run): readonly SendAction[];
  /** The single entry for native signals → neutral events. Must not throw on unknown input. */
  translate(raw: RawSignal, run: Run): readonly AgentEvent[];
  /** Required: pty delivery only happens at an empty input prompt (§6.2). */
  isAtInputPrompt(screen: ScreenProbe): boolean;
  /** Only for adapters without certain signals. */
  guessStatus?(run: Run, screen: ScreenProbe): StatusReading;
}
