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
  /**
   * The tools that exist for the agent at all (`--tools`); undefined = adapter default. Captain gets
   * a read-only set (§11). Permission to use them without asking is `allowRules`.
   */
  allowedTools?: readonly string[];
  disallowedTools?: readonly string[];
  /** Permission rules that need no approval (`--allowedTools`), e.g. `Read`, `Bash(capi:*)`. */
  allowRules?: readonly string[];
  denyRules?: readonly string[];
  permissionMode?: 'default' | 'acceptEdits' | 'dontAsk' | 'plan';
  /**
   * false: a Bash command the sandbox stops fails there; it is never retried outside the sandbox
   * (so never asks). For a verifier: it runs code to judge it, inside the sandbox only.
   */
  sandboxEscape?: boolean;
  /**
   * false: a sandboxed Bash command is not approved just for being sandboxed; only allowRules
   * approve. For a leader, whose lock is its allow list (with dontAsk, everything else is refused).
   */
  sandboxAutoAllow?: boolean;
  /**
   * The run's cwd is read-only for Bash and the Edit tools, and its git directory is not writable
   * either. For a leader: with Bash broadly allowed, this is what keeps it from writing code.
   */
  readOnlyCwd?: boolean;
  /**
   * Sandboxed commands may listen on localhost ports (Claude's sandbox.network.allowLocalBinding,
   * macOS). For workers and verifiers: a test suite that starts its server got EPERM and every Node
   * service task waited on a person (M4 acceptance, 12/17). Outside hosts stay limited.
   */
  localBinding?: boolean;
  /** More system prompt after the role's own, e.g. where Captain's skill files are. */
  appendPrompt?: string;
  /**
   * The language the person configured for replies (config `replyStyle.language`): Captain writes in
   * it from its first reply, instead of only after the reply style check objects (#194).
   */
  replyLanguage?: 'zh' | 'en';
  /**
   * Load none of the person's own MCP servers. Their tool definitions go into every request:
   * on a real setup ~170k tokens for an agent that only needs `capi` (Mac mini check, 12/15).
   * Default on; only an explicit `false` lets them in.
   */
  noUserMcp?: boolean;
  /**
   * MCP servers for this run, by name, in Claude's `mcpServers` shape with secrets already filled
   * in. Written to a file only this run's Claude reads.
   */
  mcpServers?: Readonly<Record<string, unknown>>;
  /**
   * Which of those servers' tools run without asking: `true` for every tool, or a list of tool
   * names. A server left out asks for each call, so a write tool lands in Needs you.
   */
  mcpAutoApprove?: Readonly<Record<string, true | readonly string[]>>;
  /**
   * Load the person's user settings (~/.claude/settings.json): their hooks, plugins, permission
   * rules and env. Off by default: a Stop or SessionStart hook written for their own sessions has
   * no business in an agent run (company Mac, 12/15). Project and local settings always load.
   */
  loadUserSettings?: boolean;
  /** Headless runs only. */
  maxBudgetUsd?: number;
  maxTurns?: number;
}

/** What the agent sandbox must allow and deny (§22.2); each adapter turns it into its own settings. */
export interface SandboxSpec {
  /** Captain's data directory (~/.captain). */
  captainHome: string;
  /** The daemon socket: the one Unix socket an agent may connect to. */
  socketPath: string;
  /** The person's home directory. */
  userHome: string;
  /**
   * The repository's common git directory (`git rev-parse --git-common-dir`). A worktree's
   * commits and refs live there, so it must be writable; its hooks and config must not be.
   */
  gitCommonDir?: string;
  /**
   * Git directories of local repositories the run pushes to: an origin given as a path or file://
   * URL. `git push` writes objects and refs straight into it, outside the worktree, so the sandbox
   * must open it like gitCommonDir (hooks and config stay closed). Ignored for a read-only run.
   */
  pushDirs?: readonly string[];
  /** Hosts Bash commands may reach (Claude's `*.example.com` syntax). Everything else is closed. */
  allowedDomains: readonly string[];
  /** More files no agent may read: the run's MCP config, which holds tokens. */
  secretFiles?: readonly string[];
  /** false: no retry outside the sandbox (RunPolicy.sandboxEscape). Default true. */
  allowEscape?: boolean;
  /** false: sandboxed commands still need an allow rule (RunPolicy.sandboxAutoAllow). Default true. */
  autoAllow?: boolean;
  /** Directories no Bash command may write, even the run's own cwd (RunPolicy.readOnlyCwd). */
  readOnlyDirs?: readonly string[];
  /** Commands may bind and reach localhost ports (RunPolicy.localBinding). Default false. */
  allowLocalBinding?: boolean;
  /**
   * The person's SSH agent socket: sandboxed git can fetch and push over ssh (Luke 12/17). Key
   * files stay hidden by Claude's sandbox; the agent only signs, and the network stays limited.
   */
  sshAgentSocket?: string;
}

export interface SpawnSpec {
  runId: Run['id'];
  role: Role;
  /** First message. Empty: none, the agent waits for one (a resumed Captain, a taken-over terminal). */
  brief: string;
  model: string;
  effort?: string;
  cwd: string;
  /**
   * What cwd is (§15.2): `git` (default), the task's worktree; `plain`, the directory of a tree
   * that works in no repository, shared by its tasks, with no branch to commit to.
   */
  place?: 'git' | 'plain';
  /** Continue `sessionRef` instead of starting it. */
  resume?: { note?: string };
  /**
   * Force an interactive terminal for a role that normally runs headless: Captain opened in a
   * terminal (`/term`, §11). Same session, resumed.
   */
  interactive?: boolean;
  policy: RunPolicy;
  /** Path of the `capi` binary to call from hooks (same build as the daemon). */
  capPath: string;
  /** The agent sandbox (§22.2). Absent: none, which only the fake agent in tests and CAPTAIN_SANDBOX=0 use. */
  sandbox?: SandboxSpec;
  /** Directory the adapter may write per-run files into (settings, role prompt, inbox socket). */
  runDir: string;
  /** Pre-allocated session id (a fresh UUID, or the one being resumed). */
  sessionRef: string;
  /**
   * The daemon's own environment. The adapter copies only an allow-list from it: inherited
   * agent variables (CLAUDE_CODE_*) change the agent's behaviour (spike §9).
   */
  hostEnv: Readonly<Record<string, string | undefined>>;
  /** CAPTAIN_RUN_ID, CAPTAIN_RUN_TOKEN, CAPTAIN_SOCK, CAPTAIN_HOME…, added as is. */
  captainEnv: Readonly<Record<string, string>>;
  /** Agent executable; defaults to the adapter's (e.g. `claude` on PATH). */
  agentPath?: string;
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
  /**
   * Launched without a first message (a resumed Captain): the agent waits at its prompt or on
   * stdin, so its session start means idle, not the start of a turn.
   */
  idleAtStart?: boolean;
  /** Headless only: JSON lines written to stdin right after spawn (the brief). */
  stdinLines?: readonly unknown[];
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

export type MessageSource = 'user' | 'relay';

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

/**
 * A raw native signal: a hook payload, one stream-json line, or a look at the screen (so the adapter
 * can recognise dialogs the daemon must not answer, such as Claude's workspace trust prompt).
 */
export type RawSignal =
  | {
      source: 'hook';
      /** Hook event name (`Stop`, `PostToolUse`…) or `statusline`. */
      name: string;
      data: unknown;
    }
  | { source: 'stream'; name: string; data: unknown }
  | { source: 'screen'; name: 'probe'; data: ScreenProbe };

/** What the adapter knows about the run it translates for. */
export interface RunContext {
  run: Run;
  plan: LaunchPlan;
}

export interface ApprovalDecision {
  allow: boolean;
  /** Told to the agent with a denial. */
  message?: string;
}

export interface AdapterCapabilities {
  resume: boolean;
  signals: 'hooks' | 'stream' | 'heuristic';
  /** Can restrict tools: Captain's "coordinate, don't implement" relies on it (§12). */
  toolAllowList: boolean;
  /**
   * `decide`: needs_approval can be answered from outside: the hook stays open until the person
   * decides in Captain, and its output carries the decision (`approvalReply`). `notify`: an ask is
   * only a reminder to answer in the terminal.
   */
  approvals: 'notify' | 'decide';
  headless: boolean;
}

/**
 * Claude Code notes from the spike: per-run settings must set `"crossSessionInbound": "accept"` or
 * inbox messages wait for approval; and the role prompt must say that inbox messages are relayed by
 * Captain, or the model treats them as a peer's and refuses. That prompt must also say inbox messages
 * never grant permissions. Claude wraps every inbox message as "another Claude session", so the
 * person's own words go into the terminal instead (#132, Mac mini 12/17).
 */
export interface Adapter {
  readonly id: string;
  readonly capabilities: AdapterCapabilities;
  plan(spec: SpawnSpec): LaunchPlan;
  discoverSession?(run: Run): Promise<string | null>;
  /**
   * Ways to deliver a message, tried in order. msgId lets the daemon match the resulting user_input
   * event to the delivery. `user`: the person's own words, which the agent must take as the person
   * talking. `relay`: from Captain, another agent or the daemon, which must never pass as the
   * person (#132): the agent may then refuse what only the person can allow, which is the point.
   */
  send(ctx: RunContext, text: string, msgId: string, from: MessageSource): readonly SendAction[];
  interrupt(ctx: RunContext): SendAction | null;
  /** Ways to end the session, tried in order before signals. */
  exit(ctx: RunContext): readonly SendAction[];
  /** The single entry for native signals → neutral events. Must not throw on unknown input. */
  translate(raw: RawSignal, ctx: RunContext): readonly AgentEvent[];
  /** Required: pty delivery only happens at an empty input prompt (§6.2). */
  isAtInputPrompt(screen: ScreenProbe): boolean;
  /**
   * What the waiting approval hook prints to hand the agent a decision (capabilities.approvals =
   * 'decide'). The text is in the agent's own format; the daemon never builds it.
   */
  approvalReply?(decision: ApprovalDecision): string;
  /** Only for adapters without certain signals. */
  guessStatus?(ctx: RunContext, screen: ScreenProbe): StatusReading;
}
