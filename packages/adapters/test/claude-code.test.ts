import { readFileSync } from 'node:fs';
import { AgentEventSchema, newId, type Run, type RunId, type RunState } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { claudeCodeAdapter as claude, stripControls } from '../src/index.ts';
import { rolePrompt, taskLanguage } from '../src/claude-code/role-prompt.ts';
import { INBOX_REPLY_NOTE } from '../src/claude-code/index.ts';
import type { LaunchPlan, RunContext, ScreenProbe, SpawnSpec } from '../src/types.ts';

const fixtures = JSON.parse(
  readFileSync(new URL('./fixtures/claude-code/hooks.json', import.meta.url), 'utf8'),
) as Record<string, unknown>;
// Payloads recorded from Claude Code 2.1.347 on the Mac mini (CAPTAIN_RECORD_FIXTURES=1), paths scrubbed.
const recorded = JSON.parse(
  readFileSync(new URL('./fixtures/claude-code/recorded-hooks.json', import.meta.url), 'utf8'),
) as Record<string, unknown>;
const streamLines = readFileSync(
  new URL('./fixtures/claude-code/stream.jsonl', import.meta.url),
  'utf8',
)
  .trim()
  .split('\n')
  .map((l) => JSON.parse(l) as unknown);

const runId = newId('run') as RunId;
const SESSION = '6f1d2c3b-0000-4000-8000-000000000001';

function spec(over: Partial<SpawnSpec> = {}): SpawnSpec {
  return {
    runId,
    role: 'worker',
    brief: 'Fix the flaky test',
    model: 'opus',
    effort: 'high',
    cwd: '/Users/me/repos/demo/.worktrees/t1',
    policy: { allowedTools: ['Read', 'Edit'], allowRules: ['Bash(capi:*)'] },
    capPath: '/Users/me/.captain/daemon/current/bin/capi',
    runDir: `/Users/me/.captain/runs/${runId}`,
    sessionRef: SESSION,
    hostEnv: {
      HOME: '/Users/me',
      USER: 'me',
      PATH: '/usr/bin:/bin',
      CLAUDE_CODE_SIMPLE: '1',
      CLAUDE_CODE_MESSAGING_SOCKET: '/tmp/x',
      DISABLE_TELEMETRY: '1',
      LANG: 'en_US.UTF-8',
    },
    captainEnv: { CAPTAIN_RUN_ID: runId, CAPTAIN_RUN_TOKEN: 'secret-token-123456' },
    ...over,
  };
}

function run(state: RunState = 'idle'): Run {
  return {
    id: runId,
    taskId: null,
    role: 'worker',
    adapter: 'claude-code',
    model: 'opus',
    effort: null,
    cwd: '/w',
    sessionRef: SESSION,
    resumedFrom: null,
    state,
    confidence: 'certain',
    takenOver: false,
    lastSignal: null,
    lastSignalAt: null,
    tokensIn: 0,
    tokensOut: 0,
    costUsd: null,
    costIsEstimate: true,
    ctxTokens: null,
    ctxWindow: null,
    ctxPct: null,
    diffStat: null,
    exitCode: null,
    createdAt: '2026-12-14T00:00:00.000Z',
    startedAt: null,
    endedAt: null,
  };
}

function ctx(state: RunState = 'idle', p: LaunchPlan = claude.plan(spec())): RunContext {
  return { run: run(state), plan: p };
}

const hook = (name: string, key = name, state: RunState = 'idle') =>
  claude.translate({ source: 'hook', name, data: fixtures[key] }, ctx(state));

describe('plan', () => {
  test('interactive worker: pre-allocated session, settings, inbox, prompt after --', () => {
    const p = claude.plan(spec());
    expect(p.kind).toBe('pty');
    expect(p.file).toBe('claude');
    expect(p.args).toContain('--session-id');
    expect(p.args.slice(-2)).toEqual(['--', 'Fix the flaky test']);
    const tools = p.args.indexOf('--tools');
    expect(p.args[tools + 1]).toBe('Read,Edit');
    const allowed = p.args.indexOf('--allowedTools');
    expect(p.args[allowed + 1]).toBe('Bash(capi:*)');
    expect(p.inboxPath).toBe(`${spec().runDir}/inbox.sock`);
    expect(p.args[p.args.indexOf('--messaging-socket-path') + 1]).toBe(p.inboxPath);
    expect(p.preconditions).toEqual([{ kind: 'workspace_trust', path: spec().cwd }]);
  });

  test('role prompt tells the model inbox messages come from Captain and grant nothing', () => {
    const p = claude.plan(spec());
    const prompt = p.args[p.args.indexOf('--append-system-prompt') + 1] ?? '';
    expect(prompt).toMatch(/relayed by Captain/);
    expect(prompt).toMatch(/never grant permissions/);
  });

  test('settings: every hook calls capi hook, statusLine chained, inbox accepted', () => {
    const p = claude.plan(spec());
    const file = p.setupFiles[0];
    expect(file?.path).toBe(p.args[p.args.indexOf('--settings') + 1]);
    expect(file?.mode).toBe(0o600);
    const s = JSON.parse(file?.content ?? '{}') as {
      hooks: Record<string, { hooks: { command: string }[] }[]>;
      statusLine: { command: string };
      crossSessionInbound: string;
    };
    expect(s.crossSessionInbound).toBe('accept');
    expect(s.hooks['Stop']?.[0]?.hooks[0]?.command).toBe(
      "'/Users/me/.captain/daemon/current/bin/capi' hook Stop",
    );
    expect(Object.keys(s.hooks)).toHaveLength(10);
    expect(s.hooks['PostToolUseFailure']?.[0]).toMatchObject({ matcher: '*' });
    expect(s.statusLine.command).toMatch(/hook statusline$/);
  });

  test('sandbox: absent from settings unless the spec asks for it', () => {
    const p = claude.plan(spec());
    const s = JSON.parse(p.setupFiles[0]?.content ?? '{}') as Record<string, unknown>;
    expect(s['sandbox']).toBeUndefined();
    expect(s['permissions']).toBeUndefined();
  });

  test('sandbox: secrets unreadable, git hooks and config unwritable, one socket, escapes ask', () => {
    const p = claude.plan(
      spec({
        sandbox: {
          captainHome: '/Users/me/.captain',
          socketPath: '/Users/me/.captain/captaind.sock',
          userHome: '/Users/me',
          gitCommonDir: '/Users/me/repos/demo/.git',
          allowedDomains: ['github.com'],
        },
      }),
    );
    const s = JSON.parse(p.setupFiles[0]?.content ?? '{}') as {
      sandbox: {
        enabled: boolean;
        allowUnsandboxedCommands: boolean;
        filesystem: { denyRead: string[]; allowWrite: string[]; denyWrite: string[] };
        network: { allowUnixSockets: string[]; allowedDomains: string[] };
      };
      permissions: { deny: string[] };
      hooks: Record<string, unknown>;
    };
    expect(s.sandbox.enabled).toBe(true);
    // A command the sandbox stops may be retried outside it only as a permission request (Needs you).
    expect(s.sandbox.allowUnsandboxedCommands).toBe(true);
    expect(s.sandbox.filesystem.denyRead).toContain('/Users/me/.captain/user.key');
    expect(s.sandbox.filesystem.allowWrite).toEqual(['/Users/me/repos/demo/.git']);
    expect(s.sandbox.filesystem.denyWrite).toEqual(
      expect.arrayContaining([
        '/Users/me/repos/demo/.git/hooks',
        '/Users/me/repos/demo/.git/config',
        '/Users/me/.captain/captain.db',
        '/Users/me/.captain/runs',
        '/Users/me/Library/LaunchAgents',
        '/Users/me/.claude',
        '/Users/me/.zshrc',
      ]),
    );
    // The worktrees live under captainHome and must stay writable.
    expect(s.sandbox.filesystem.denyWrite).not.toContain('/Users/me/.captain');
    expect(s.sandbox.filesystem.denyWrite.some((d) => d.includes('worktrees'))).toBe(false);
    expect(s.sandbox.network.allowUnixSockets).toEqual(['/Users/me/.captain/captaind.sock']);
    expect(s.sandbox.network.allowedDomains).toEqual(['github.com']);
    // The Read tool is not sandboxed: the same secret is denied to it by a permission rule.
    expect(s.permissions.deny).toContain('Read(//Users/me/.captain/user.key)');
    expect(s.permissions.deny.some((r) => r.endsWith('/.captain/**)'))).toBe(false);
    // Ten events, plus PreToolUse for Bash because this run may leave the sandbox (it asks).
    expect(Object.keys(s.hooks)).toHaveLength(11);
  });

  test('localBinding opens localhost ports to sandboxed commands, off by default', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      allowedDomains: ['github.com'],
    };
    const net = (policy: SpawnSpec['policy']) =>
      (
        JSON.parse(claude.plan(spec({ sandbox, policy })).setupFiles[0]?.content ?? '{}') as {
          sandbox: { network: { allowLocalBinding?: boolean; allowedDomains: string[] } };
        }
      ).sandbox.network;
    expect(net({}).allowLocalBinding).toBeUndefined();
    expect(net({ localBinding: true })).toMatchObject({
      allowLocalBinding: true,
      allowedDomains: ['github.com'],
    });
  });

  test('an SSH agent socket (workers, Luke 12/17) is reachable in the sandbox and set in env', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      allowedDomains: ['github.com'],
    };
    const agent = '/private/tmp/com.apple.launchd.x/Listeners';
    const p = claude.plan(spec({ sandbox: { ...sandbox, sshAgentSocket: agent } }));
    const s = JSON.parse(p.setupFiles[0]?.content ?? '{}') as {
      sandbox: { network: { allowUnixSockets: string[] } };
    };
    expect(s.sandbox.network.allowUnixSockets).toEqual([sandbox.socketPath, agent]);
    expect(p.env['SSH_AUTH_SOCK']).toBe(agent);
    // Without it, a host SSH_AUTH_SOCK never reaches the agent (env allow-list).
    const plain = claude.plan(
      spec({ sandbox, hostEnv: { PATH: '/usr/bin:/bin', SSH_AUTH_SOCK: agent } }),
    );
    expect(plain.env['SSH_AUTH_SOCK']).toBeUndefined();
  });

  test('env: allow-list only, capi first on PATH, CAPTAIN_* added', () => {
    const { env } = claude.plan(spec());
    expect(
      Object.keys(env).filter((k) => k.startsWith('CLAUDE_') || k === 'DISABLE_TELEMETRY'),
    ).toEqual([]);
    expect(env['PATH']).toBe('/Users/me/.captain/daemon/current/bin:/usr/bin:/bin');
    expect(env['CAPTAIN_RUN_ID']).toBe(runId);
    expect(env['TERM']).toBe('xterm-256color');
  });

  test('resume: --resume, no new system prompt, note as first message', () => {
    const p = claude.plan(
      spec({ resume: { note: 'You were interrupted; check the worktree first.' } }),
    );
    expect(p.args).toContain('--resume');
    expect(p.args).not.toContain('--session-id');
    expect(p.args).not.toContain('--append-system-prompt');
    expect(p.args.at(-1)).toMatch(/interrupted/);
  });

  test('captain in a terminal (/term): pty, resumed, no first message', () => {
    const p = claude.plan(spec({ role: 'captain', brief: '', interactive: true, resume: {} }));
    expect(p.kind).toBe('pty');
    expect(p.args).toContain('--resume');
    expect(p.args).not.toContain('-p');
    expect(p.args).not.toContain('--');
    expect(p.preconditions).toEqual([{ kind: 'workspace_trust', path: spec().cwd }]);
    const headless = claude.plan(spec({ role: 'captain', brief: '', resume: {} }));
    expect(headless.kind).toBe('headless');
    expect(headless.stdinLines).toBeUndefined();
    expect(p.idleAtStart).toBe(true);
    expect(headless.idleAtStart).toBe(true);
    expect(claude.plan(spec()).idleAtStart).toBeUndefined();
  });

  test('--strict-mcp-config for every role unless noUserMcp is false', () => {
    const p = claude.plan(spec({ role: 'captain', policy: { noUserMcp: true } }));
    expect(p.args).toContain('--strict-mcp-config');
    for (const role of ['worker', 'leader', 'verifier'] as const) {
      expect(claude.plan(spec({ role })).args).toContain('--strict-mcp-config');
    }
    expect(claude.plan(spec({ policy: { noUserMcp: false } })).args).not.toContain(
      '--strict-mcp-config',
    );
  });

  test("permission mode is always explicit: acceptEdits unless the role sets one (Claude's default is auto)", () => {
    const args = claude.plan(spec()).args;
    expect(args[args.indexOf('--permission-mode') + 1]).toBe('acceptEdits');
    const cap = claude.plan(spec({ role: 'captain', policy: { permissionMode: 'dontAsk' } })).args;
    expect(cap[cap.indexOf('--permission-mode') + 1]).toBe('dontAsk');
    expect(cap.filter((a) => a === '--permission-mode')).toHaveLength(1);
  });

  test("user settings: left out unless asked for, so the person's own hooks stay out of agents", () => {
    const args = claude.plan(spec()).args;
    expect(args[args.indexOf('--setting-sources') + 1]).toBe('project,local');
    expect(claude.plan(spec({ policy: { loadUserSettings: true } })).args).not.toContain(
      '--setting-sources',
    );
  });

  test('mcp: a 0600 file only this run reads, its tools pre-approved, closed to Bash and Read', () => {
    const server = {
      type: 'http',
      url: 'https://mcp.atlassian.com/v2/mcp',
      headers: { Authorization: 'Basic c2VjcmV0' },
    };
    const p = claude.plan(
      spec({
        role: 'captain',
        policy: {
          noUserMcp: true,
          allowRules: ['Read'],
          mcpServers: { atlassian: server, jira: server, other: server },
          mcpAutoApprove: { atlassian: true, jira: ['search'] },
        },
        sandbox: {
          captainHome: '/Users/me/.captain',
          socketPath: '/Users/me/.captain/captaind.sock',
          userHome: '/Users/me',
          allowedDomains: [],
        },
      }),
    );
    const mcpPath = `/Users/me/.captain/runs/${runId}/mcp.json`;
    const file = p.setupFiles.find((f) => f.path === mcpPath);
    expect(file?.mode).toBe(0o600);
    expect(JSON.parse(file?.content ?? '{}')).toEqual({
      mcpServers: { atlassian: server, jira: server, other: server },
    });
    expect(p.args).toContain(`--mcp-config=${mcpPath}`);
    expect(p.args).toContain('--strict-mcp-config');
    const allowed = p.args.indexOf('--allowedTools');
    // `other` is not auto-approved: each of its calls asks.
    expect(p.args.slice(allowed + 1, allowed + 4)).toEqual([
      'Read',
      'mcp__atlassian',
      'mcp__jira__search',
    ]);
    expect(p.args.some((a) => a.startsWith('mcp__other'))).toBe(false);

    const settings = JSON.parse(p.setupFiles[0]?.content ?? '{}') as {
      sandbox: { filesystem: { denyRead: string[] } };
      permissions: { deny: string[] };
    };
    expect(settings.sandbox.filesystem.denyRead).toContain(mcpPath);
    expect(settings.sandbox.filesystem.denyRead).toContain('/Users/me/.captain/secrets');
    expect(settings.permissions.deny).toContain(`Read(/${mcpPath})`);
    expect(settings.permissions.deny).toContain('Read(//Users/me/.captain/secrets/**)');
  });

  test('mcp: none configured, no file and no flag', () => {
    const p = claude.plan(spec());
    expect(p.setupFiles).toHaveLength(1);
    expect(p.args.some((a) => a.startsWith('--mcp-config'))).toBe(false);
  });

  test('captain is headless: stream-json, brief on stdin, no trust precondition', () => {
    const p = claude.plan(spec({ role: 'captain', policy: { maxBudgetUsd: 2 } }));
    expect(p.kind).toBe('headless');
    expect(p.args).toEqual(
      expect.arrayContaining(['-p', '--input-format', 'stream-json', '--verbose']),
    );
    expect(p.args).not.toContain('--');
    expect(p.args).toContain('--max-budget-usd');
    expect(p.stdinLines).toEqual([
      { type: 'user', message: { role: 'user', content: 'Fix the flaky test' } },
    ]);
    expect(p.preconditions).toEqual([]);
    expect(p.env['TERM']).toBeUndefined();
  });

  test('refuses an inbox path over the macOS socket limit', () => {
    expect(() => claude.plan(spec({ runDir: `/${'x'.repeat(120)}` }))).toThrow(/socket path/);
  });
});

describe('translate hooks', () => {
  test('every fixture yields only schema-valid events', () => {
    for (const [key, data] of Object.entries(fixtures)) {
      const name = key.split('.')[0] ?? key;
      for (const e of claude.translate({ source: 'hook', name, data }, ctx('working'))) {
        expect(AgentEventSchema.safeParse(e).success, `${key}: ${JSON.stringify(e)}`).toBe(true);
      }
    }
  });

  test('SessionStart', () => {
    expect(hook('SessionStart')).toEqual([
      { t: 'session_started', sessionRef: SESSION, source: 'startup' },
    ]);
  });

  test('UserPromptSubmit starts a turn when idle, joins it when working', () => {
    expect(hook('UserPromptSubmit').map((e) => e.t)).toEqual(['turn_started', 'user_input']);
    expect(hook('UserPromptSubmit', 'UserPromptSubmit', 'working')).toEqual([
      { t: 'user_input', text: 'run the tests before changing anything', midTurn: true },
    ]);
  });

  test('PostToolUse: one-line summary and PR ref', () => {
    expect(hook('PostToolUse', 'PostToolUse.bash_pr')).toEqual([
      {
        t: 'tool_call',
        name: 'Bash',
        // The same call's permission id, so an ask for it closes once it has run.
        answers: [expect.stringMatching(/^r_\w+:Bash:[0-9a-f]{8}$/), 'toolu_01'],
        summary: 'Bash: gh pr create --fill → owner/repo#12',
        ok: true,
        refs: [{ kind: 'pr', value: 'https://github.com/owner/repo/pull/12' }],
      },
    ]);
    expect(hook('PostToolUse', 'PostToolUse.edit')).toEqual([
      {
        t: 'tool_call',
        name: 'Edit',
        answers: [expect.stringMatching(/:Edit:/)],
        summary: 'Edit: /Users/me/repos/demo/src/a.ts',
        ok: true,
        refs: [{ kind: 'file', value: '/Users/me/repos/demo/src/a.ts' }],
      },
    ]);
  });

  test('PermissionRequest → needs_approval', () => {
    expect(hook('PermissionRequest')).toEqual([
      {
        t: 'needs_approval',
        requestId: expect.stringMatching(new RegExp(`^${runId}:Bash:[0-9a-f]{8}$`)) as string,
        tool: 'Bash',
        detail: 'Bash: rm -rf build',
      },
    ]);
  });

  test('Stop: idle, with background work flagged', () => {
    expect(hook('Stop')).toEqual([
      { t: 'turn_ended', lastMessage: 'Done. Tests pass.', backgroundWork: false },
    ]);
    expect(hook('Stop', 'Stop.background')[0]).toMatchObject({ backgroundWork: true });
  });

  test('StopFailure, Interrupt, SessionEnd', () => {
    expect(hook('StopFailure')).toEqual([
      { t: 'error', kind: 'rate_limit', message: '429 rate limit reached', retryable: true },
    ]);
    expect(hook('Interrupt')).toEqual([{ t: 'interrupted' }]);
    expect(hook('SessionEnd')).toEqual([{ t: 'session_ended', reason: 'prompt_input_exit' }]);
  });

  test('statusline → cumulative usage estimate', () => {
    expect(hook('statusline')).toEqual([
      {
        t: 'usage',
        source: 'statusline',
        estimate: true,
        costUsd: 0.0123,
        ctxTokens: 62000,
        ctxWindow: 1000000,
        ctxPct: 15,
      },
    ]);
  });

  test('garbage and unknown hooks never throw', () => {
    for (const data of [null, 42, 'x', [], { prompt: 7 }, { background_tasks: 'no' }]) {
      for (const name of [
        'SessionStart',
        'Stop',
        'PostToolUse',
        'statusline',
        'Notification',
        'Nope',
      ]) {
        expect(() => claude.translate({ source: 'hook', name, data }, ctx())).not.toThrow();
      }
    }
  });
});

describe('translate recorded Claude Code payloads', () => {
  const rec = (key: string, state: RunState = 'working') =>
    claude.translate(
      { source: 'hook', name: key.split('.')[0] ?? key, data: recorded[key] },
      ctx(state),
    );
  const REC_SESSION = '7739c215-7aab-4cce-9538-c96d234d7c3e';

  test('every recorded payload yields only schema-valid events', () => {
    for (const key of Object.keys(recorded)) {
      for (const e of rec(key)) {
        expect(AgentEventSchema.safeParse(e).success, `${key}: ${JSON.stringify(e)}`).toBe(true);
      }
    }
  });

  test('a session: start, prompt, tools, Stop, end', () => {
    expect(rec('SessionStart')).toEqual([
      { t: 'session_started', sessionRef: REC_SESSION, source: 'startup' },
    ]);
    expect(rec('UserPromptSubmit', 'idle').map((e) => e.t)).toEqual(['turn_started', 'user_input']);
    expect(rec('PostToolUse.bash')).toEqual([
      expect.objectContaining({
        t: 'tool_call',
        name: 'Bash',
        summary: 'Bash: echo captain-contract',
      }),
    ]);
    expect(rec('PostToolUse.edit')).toEqual([
      expect.objectContaining({ t: 'tool_call', name: 'Edit', ok: true }),
    ]);
    expect(rec('Stop')).toEqual([{ t: 'turn_ended', lastMessage: 'DONE', backgroundWork: false }]);
    expect(rec('SessionEnd')).toEqual([{ t: 'session_ended', reason: 'prompt_input_exit' }]);
  });

  test('PostToolUseFailure → a failed tool_call with the first line of the error', () => {
    expect(rec('PostToolUseFailure')).toEqual([
      {
        t: 'tool_call',
        answers: [expect.any(String), 'toolu_01EcxiDjL4kUDEsX9Ho3kjwK'],
        name: 'Bash',
        summary: 'Bash: ls ./no-such-file — failed: Exit code 1',
        ok: false,
      },
    ]);
  });

  test('a host the sandbox refused, then Claude’s network prompt → blocked network with the host', () => {
    // Payloads as Claude Code 2.1.351 sent them on the Mac mini (12/17, PR 120 round 3, check 9).
    const c = ctx('working');
    const hook = (name: string, data: unknown) =>
      claude.translate({ source: 'hook', name, data }, c);
    hook('PostToolUseFailure', {
      session_id: 's',
      hook_event_name: 'PostToolUseFailure',
      tool_name: 'Bash',
      tool_input: { command: 'curl -sS https://example.com' },
      error:
        'Exit code 6\ncurl: (6) Could not resolve host\n<sandbox_violations> deny network-outbound example.com:443 </sandbox_violations>',
    });
    const notice = {
      session_id: 's',
      hook_event_name: 'Notification',
      message: 'A sandboxed command needs network access',
      notification_type: 'permission_prompt',
    };
    expect(hook('Notification', notice)).toEqual([
      { t: 'blocked', kind: 'network', detail: 'example.com:443' },
    ]);
    // The host is used once; a later prompt without a refused call names none.
    expect(hook('Notification', notice)).toEqual([{ t: 'blocked', kind: 'network' }]);
    expect(
      hook('Notification', { ...notice, message: 'Claude is waiting for your input' }),
    ).toEqual([]);
    expect(hook('Notification', { ...notice, notification_type: 'idle_prompt' })).toEqual([]);
  });

  test('PermissionRequest carries no tool_use_id: the request id is run, tool and input', () => {
    expect(recorded['PermissionRequest']).not.toHaveProperty('tool_use_id');
    const [first] = rec('PermissionRequest');
    expect(first).toEqual(
      expect.objectContaining({ t: 'needs_approval', requestId: `${runId}:Bash:48d267c1` }),
    );
    // Same tool, different input: a different request, so each decision reaches its own hook.
    const other = claude.translate(
      {
        source: 'hook',
        name: 'PermissionRequest',
        data: { ...(recorded['PermissionRequest'] as object), tool_input: { command: 'ls' } },
      },
      ctx(),
    );
    expect(other[0]).not.toEqual(expect.objectContaining({ requestId: `${runId}:Bash:48d267c1` }));
  });

  test('approvalReply speaks PermissionRequest decision control', () => {
    expect(JSON.parse(claude.approvalReply?.({ allow: true }) ?? '')).toEqual({
      hookSpecificOutput: { hookEventName: 'PermissionRequest', decision: { behavior: 'allow' } },
    });
    expect(JSON.parse(claude.approvalReply?.({ allow: false, message: 'not prod' }) ?? '')).toEqual(
      {
        hookSpecificOutput: {
          hookEventName: 'PermissionRequest',
          decision: { behavior: 'deny', message: 'not prod' },
        },
      },
    );
  });

  test('statusline: cumulative cost and context', () => {
    expect(rec('statusline')).toEqual([
      expect.objectContaining({
        t: 'usage',
        source: 'statusline',
        ctxTokens: 50334,
        ctxWindow: 1000000,
        ctxPct: 13,
      }),
    ]);
  });
});

describe('translate stream (headless)', () => {
  test('assistant text and exact cumulative cost only; lifecycle comes from hooks', () => {
    const p = claude.plan(spec({ role: 'captain' }));
    const events = streamLines.flatMap((data) =>
      claude.translate({ source: 'stream', name: 'line', data }, ctx('working', p)),
    );
    expect(events).toEqual([
      { t: 'assistant_text', text: 'Looking at the task.' },
      { t: 'usage', source: 'stream', estimate: false, costUsd: 0.0034 },
      { t: 'usage', source: 'stream', estimate: false, costUsd: 0.0053 },
    ]);
  });

  test('headless context use: latest call tokens, window from the result (#182)', () => {
    const p = claude.plan(spec({ role: 'captain' }));
    const c = ctx('working', p);
    const line = (data: unknown) => claude.translate({ source: 'stream', name: 'line', data }, c);
    const call = (tokens: [number, number, number], parent: string | null = null) => ({
      type: 'assistant',
      parent_tool_use_id: parent,
      message: {
        model: 'claude-haiku-4-5',
        content: [{ type: 'tool_use', id: 't', name: 'Bash', input: {} }],
        usage: {
          input_tokens: tokens[0],
          cache_creation_input_tokens: tokens[1],
          cache_read_input_tokens: tokens[2],
          output_tokens: 99,
        },
      },
    });
    // No window yet: tokens only.
    expect(line(call([10, 2000, 18000]))).toEqual([
      { t: 'usage', source: 'stream', estimate: false, ctxTokens: 20010 },
    ]);
    // A subagent's call is its own context.
    expect(line(call([5, 0, 190000], 'toolu_1'))).toEqual([]);
    expect(
      line({
        type: 'result',
        total_cost_usd: 0.01,
        modelUsage: {
          'claude-haiku-4-5': { contextWindow: 200000 },
          'claude-opus-4-1': { contextWindow: 1000000 },
        },
      }),
    ).toEqual([
      { t: 'usage', source: 'stream', estimate: false, costUsd: 0.01 },
      {
        t: 'usage',
        source: 'stream',
        estimate: false,
        ctxTokens: 20010,
        ctxWindow: 200000,
        ctxPct: 10,
      },
    ]);
    // Next turn: the window is known from the first.
    expect(line(call([10, 500, 39490]))).toEqual([
      {
        t: 'usage',
        source: 'stream',
        estimate: false,
        ctxTokens: 40000,
        ctxWindow: 200000,
        ctxPct: 20,
      },
    ]);
  });
});

function screen(lines: string[], row: number, col: number): ScreenProbe {
  return { lines, cursor: { row, col }, cols: 80, rows: lines.length };
}

describe('translate stream: context window without a model name', () => {
  test('the largest window listed stands in', () => {
    const p = claude.plan(spec({ role: 'captain' }));
    // A run of its own: context state is kept per run.
    const c: RunContext = {
      ...ctx('working', p),
      run: { ...run('working'), id: newId('run') as RunId },
    };
    const line = (data: unknown) => claude.translate({ source: 'stream', name: 'line', data }, c);
    line({ type: 'assistant', message: { content: [], usage: { input_tokens: 50000 } } });
    expect(line({ type: 'result', modelUsage: { a: { contextWindow: 200000 }, b: {} } })).toEqual([
      {
        t: 'usage',
        source: 'stream',
        estimate: false,
        ctxTokens: 50000,
        ctxWindow: 200000,
        ctxPct: 25,
      },
    ]);
  });
});

describe('screen', () => {
  test('empty prompt, with or without box, placeholder after cursor allowed', () => {
    expect(
      claude.isAtInputPrompt(
        screen(['', '─'.repeat(20), '❯ Try "fix lint"', '─'.repeat(20)], 2, 2),
      ),
    ).toBe(true);
    expect(claude.isAtInputPrompt(screen(['╭───╮', '│ > │', '╰───╯'], 1, 4))).toBe(true);
  });

  test('typed text, wrong cursor line or any dialog → not at prompt', () => {
    expect(claude.isAtInputPrompt(screen(['❯ half typed'], 0, 12))).toBe(false);
    expect(claude.isAtInputPrompt(screen(['❯ ', 'other'], 1, 0))).toBe(false);
    const permission = ['Do you want to proceed?', '❯ 1. Yes', '  2. No', '❯ '];
    expect(claude.isAtInputPrompt(screen(permission, 3, 2))).toBe(false);
  });

  test('trust dialog is reported as blocked and is never "at prompt"', () => {
    const trust = screen(
      [
        'Do you trust the files in this folder?',
        '',
        '  1. Yes, I trust this folder',
        '❯ 2. No, exit',
      ],
      3,
      2,
    );
    expect(claude.isAtInputPrompt(trust)).toBe(false);
    expect(
      claude.translate({ source: 'screen', name: 'probe', data: trust }, ctx('starting')),
    ).toEqual([{ t: 'blocked', kind: 'workspace_trust', detail: spec().cwd }]);
  });
});

describe('send', () => {
  const inbox = (content: string, id: string, relay = false) => ({
    via: 'socket',
    path: `${spec().runDir}/inbox.sock`,
    frame: {
      type: 'user',
      session_id: SESSION,
      message: { role: 'user', content: relay ? `${content}\n\n${INBOX_REPLY_NOTE}` : content },
      msg_id: id,
      priority: 'next',
    },
  });

  test('an inbox message says how to answer: there is no session to SendMessage back to (#182)', () => {
    expect(INBOX_REPLY_NOTE).toMatch(/SendMessage/);
    expect(INBOX_REPLY_NOTE).toMatch(/capi ask create/);
  });

  test('interactive, relayed (Captain, agents, daemon): inbox only, never typed (#132)', () => {
    expect(claude.send(ctx(), 'hello', 'm1', 'relay')).toEqual([inbox('hello', 'm1', true)]);
  });

  test("interactive, the person's own words: typed as a paste, inbox as fallback (#132)", () => {
    expect(claude.send(ctx(), 'line 1\nline 2\u001b[201~', 'm1', 'user')).toEqual([
      {
        via: 'pty',
        bytes: '\u001b[200~line 1\nline 2[201~\u001b[201~\r',
        requireInputPrompt: true,
      },
      inbox('line 1\nline 2\u001b[201~', 'm1'),
    ]);
  });

  test('headless: stdin line; interrupt is a control_request', () => {
    const c = ctx('working', claude.plan(spec({ role: 'verifier' })));
    for (const from of ['user', 'relay'] as const)
      expect(claude.send(c, 'go', 'm2', from)).toEqual([
        { via: 'stdin', line: { type: 'user', message: { role: 'user', content: 'go' } } },
      ]);
    expect(claude.interrupt(c)).toMatchObject({
      via: 'stdin',
      line: { type: 'control_request', request: { subtype: 'interrupt' } },
    });
    expect(claude.exit(c)).toEqual([]);
  });

  test('pty exit requires the input prompt; control characters are stripped', () => {
    expect(claude.exit(ctx())).toEqual([
      { via: 'pty', bytes: '/exit\r', requireInputPrompt: true },
    ]);
    expect(stripControls('a\u001b[201~b\u0007c\nd')).toBe('a[201~bc\nd');
  });
});

describe('role prompt', () => {
  test('a worker is told to hand its task over to verify', () => {
    const p = rolePrompt('worker');
    expect(p).toContain('--kind evidence');
    expect(p).toContain('--intent verify');
  });

  test('a leader never sends the person to push: who pushes is spelled out', () => {
    const p = rolePrompt('leader');
    expect(p).toContain('Pushing is never the person’s job');
    expect(p).toContain('git push origin captain/<its task id>');
    expect(p).toContain('never ask the person about a push');
    const w = rolePrompt('worker');
    expect(w).toContain('git push origin captain/<your task id>');
    expect(w).toContain('needs nobody’s approval');
    expect(w).toContain('Never ask the person to run git for you');
  });

  test('a Chinese brief puts the task language in the system prompt', () => {
    const promptOf = (over: Partial<SpawnSpec>) => {
      const args = claude.plan(spec(over)).args;
      return args[args.indexOf('--append-system-prompt') + 1] ?? '';
    };
    const zh = promptOf({
      role: 'leader',
      brief: `给登录页加验证码\n\n${'English guide. '.repeat(200)}`,
    });
    expect(zh).toContain('Your task is written in Chinese');
    expect(zh).toContain('中文');
    const en = promptOf({ role: 'leader', brief: 'Add a captcha to the login page' });
    expect(en).not.toContain('Your task is written in Chinese');
    expect(en).toContain("language of your task's title and brief");
    expect(taskLanguage('修复 PR 冲突')).toBe('other');
    expect(taskLanguage('修复登录页的 PR 冲突')).toBe('zh');
    expect(rolePrompt('captain')).toContain('language they write to you in');
  });

  test('Captain writes in the configured reply language from its first reply (#194)', () => {
    const zh = rolePrompt('captain', 'git', 'other', 'zh');
    expect(zh).toContain('The person reads you in Chinese (中文)');
    expect(zh).toContain('from your very first reply');
    expect(zh).not.toContain('language they write to you in');
    expect(rolePrompt('captain', 'git', 'other', 'en')).toContain(
      'The person reads you in English',
    );
    // Nothing configured: the person's own language, as before.
    expect(rolePrompt('captain')).toContain('language they write to you in');
  });

  test('workers wait for an answer with capi wait, not a polling loop (#194)', () => {
    for (const place of ['git', 'plain'] as const) {
      const p = rolePrompt('worker', place);
      expect(p).toContain('capi wait --any <ask id>:answered,dismissed --timeout 90s');
      expect(p).toContain('never poll `capi ask list`');
    }
  });

  test("Captain knows the person's hand-made tasks are theirs (#194)", () => {
    const p = rolePrompt('captain');
    expect(p).toContain('created by the person, by hand');
    expect(p).toContain('never ask where it came from');
  });

  test("Captain acts on its own plan's check findings, fills root acceptance, lets status notices be", () => {
    const p = rolePrompt('captain');
    expect(p).toContain('the top-level task of a tree too');
    expect(p).toMatch(/do not ask the person whether to apply them/);
    expect(p).toMatch(/capi comment resolve <thread>/);
    expect(p).toMatch(/Status notices .* need no reply/);
  });
});

describe('sandbox escape', () => {
  test('a policy without escape never retries outside the sandbox', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      allowedDomains: [],
    };
    const settings = (over: Partial<SpawnSpec>) =>
      JSON.parse(claude.plan(spec({ sandbox, ...over })).setupFiles[0]?.content ?? '{}') as {
        sandbox: { allowUnsandboxedCommands: boolean };
      };
    expect(settings({}).sandbox.allowUnsandboxedCommands).toBe(true);
    expect(
      settings({ role: 'verifier', policy: { allowedTools: ['Bash'], sandboxEscape: false } })
        .sandbox.allowUnsandboxedCommands,
    ).toBe(false);
  });

  test('a local-path origin is writable for push, its hooks and config are not', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      gitCommonDir: '/Users/me/repos/demo/.git',
      pushDirs: ['/Users/me/origin.git'],
      allowedDomains: [],
    };
    const fsOf = (over: Partial<SpawnSpec>) =>
      (
        JSON.parse(claude.plan(spec({ sandbox, ...over })).setupFiles[0]?.content ?? '{}') as {
          sandbox: { filesystem: { allowWrite: string[]; denyWrite: string[] } };
        }
      ).sandbox.filesystem;
    const w = fsOf({});
    expect(w.allowWrite).toEqual(['/Users/me/repos/demo/.git', '/Users/me/origin.git']);
    expect(w.denyWrite).toEqual(
      expect.arrayContaining(['/Users/me/origin.git/hooks', '/Users/me/origin.git/config']),
    );
    const ro = fsOf({ role: 'leader', policy: { readOnlyCwd: true } });
    expect(ro.allowWrite).toEqual([]);
  });

  test('a policy without auto-allow approves sandboxed commands only by its allow rules', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      allowedDomains: [],
    };
    const s = JSON.parse(
      claude.plan(
        spec({
          sandbox,
          role: 'leader',
          policy: { sandboxAutoAllow: false, sandboxEscape: false },
        }),
      ).setupFiles[0]?.content ?? '{}',
    ) as { sandbox: { autoAllowBashIfSandboxed: boolean; allowUnsandboxedCommands: boolean } };
    expect(s.sandbox).toMatchObject({
      autoAllowBashIfSandboxed: false,
      allowUnsandboxedCommands: false,
    });
  });
});

describe('read-only cwd (a leader)', () => {
  test('the cwd and its git directory are closed to Bash writes and to the Edit tools', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      gitCommonDir: '/Users/me/repo/.git',
      allowedDomains: [],
    };
    const settingsOf = (readOnlyCwd: boolean) =>
      JSON.parse(
        claude.plan(spec({ sandbox, role: 'leader', policy: { readOnlyCwd } })).setupFiles[0]
          ?.content ?? '{}',
      ) as {
        sandbox: { filesystem: { allowWrite: string[]; denyWrite: string[] } };
        permissions: { deny: string[] };
      };
    const cwd = spec({}).cwd;
    const ro = settingsOf(true);
    expect(ro.sandbox.filesystem.denyWrite).toContain(cwd);
    expect(ro.sandbox.filesystem.allowWrite).not.toContain('/Users/me/repo/.git');
    expect(ro.sandbox.filesystem.denyWrite).toContain('/Users/me/repo/.git');
    expect(ro.permissions.deny).toContain(`Edit(/${cwd}/**)`);
    const rw = settingsOf(false);
    expect(rw.sandbox.filesystem.denyWrite).not.toContain(cwd);
    expect(rw.sandbox.filesystem.allowWrite).toContain('/Users/me/repo/.git');
  });
});

describe('PreToolUse hook (sandbox retries ask)', () => {
  test('only for runs that may leave the sandbox, and only for Bash', () => {
    const sandbox = {
      captainHome: '/Users/me/.captain',
      socketPath: '/Users/me/.captain/captaind.sock',
      userHome: '/Users/me',
      allowedDomains: [],
    };
    const hooksOf = (sandboxEscape: boolean) =>
      (
        JSON.parse(
          claude.plan(spec({ sandbox, policy: { sandboxEscape } })).setupFiles[0]?.content ?? '{}',
        ) as { hooks: Record<string, { matcher?: string }[] | undefined> }
      ).hooks['PreToolUse'];
    expect(hooksOf(true)?.[0]?.matcher).toBe('Bash');
    expect(hooksOf(false)).toBeUndefined();
  });
});

describe('claude.ai connectors', () => {
  test('agents never get the person’s claude.ai connectors; Captain keeps them', () => {
    const settingsOf = (role: SpawnSpec['role']) => {
      const p = claude.plan(spec({ role }));
      return {
        settings: JSON.parse(p.setupFiles[0]?.content ?? '{}') as Record<string, unknown>,
        env: p.env,
      };
    };
    for (const role of ['worker', 'leader', 'verifier'] as const) {
      const { settings, env } = settingsOf(role);
      expect(settings['disableClaudeAiConnectors']).toBe(true);
      expect(env['ENABLE_CLAUDEAI_MCP_SERVERS']).toBe('false');
    }
    const captain = settingsOf('captain');
    expect(captain.settings['disableClaudeAiConnectors']).toBeUndefined();
    expect(captain.env['ENABLE_CLAUDEAI_MCP_SERVERS']).toBeUndefined();
  });
});
