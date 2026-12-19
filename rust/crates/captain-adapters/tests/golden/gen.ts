// Golden data for the Rust port of the Claude Code adapter: the frozen TS adapter's own output for
// a set of inputs, plus the deliberate differences in rustOnly below. Regenerate with
//   node rust/crates/captain-adapters/tests/golden/gen.ts > rust/crates/captain-adapters/tests/golden/claude-code.json
// The Rust tests (tests/golden.rs) must reproduce every value exactly.
import { claudeCodeAdapter } from '../../../../../packages/adapters/src/index.ts';

// Where Rust deliberately differs from the frozen TS adapter, applied on top of its output.
// The sandbox also closes the database, every run's directory (other runs' mcp.json hold their
// run tokens), the spool, logs and backups, and denies edits to connectors.json.
function rustOnly(plan: any): any {
  const home = '/Users/l/.captain';
  const files = ['captain.db', 'captain.db-wal', 'captain.db-shm'].map((f) => `${home}/${f}`);
  const dirs = ['secrets', 'runs', 'spool', 'logs', 'backups'].map((d) => `${home}/${d}`);
  for (const f of plan.setupFiles ?? []) {
    if (!String(f.path).endsWith('/claude-settings.json')) continue;
    const s = JSON.parse(f.content);
    const fsys = s.sandbox?.filesystem;
    if (fsys === undefined) continue;
    const secrets = fsys.denyRead.filter((p: string) => !dirs.includes(p));
    secrets.splice(2, 0, ...files);
    fsys.denyRead = [...secrets, ...dirs];
    const deny: string[] = s.permissions.deny;
    const tail = deny.slice(deny.indexOf(`Edit(/${home}/config.json)`) + 1);
    s.permissions.deny = [
      ...secrets.flatMap((p: string) => [`Read(/${p})`, `Edit(/${p})`]),
      ...dirs.flatMap((p) => [`Read(/${p}/**)`, `Edit(/${p}/**)`]),
      `Edit(/${home}/config.json)`,
      `Edit(/${home}/connectors.json)`,
      ...tail,
    ];
    f.content = JSON.stringify(s, null, 2) + '\n';
  }
  return plan;
}

const long = 'x'.repeat(3990) + '中文内容'.repeat(10);
const sandbox = {
  captainHome: '/Users/l/.captain/',
  socketPath: '/Users/l/.captain/captaind.sock',
  userHome: '/Users/l',
  gitCommonDir: '/Users/l/repo/.git',
  pushDirs: ['/Users/l/origin.git', '/Users/l/repo/.git'],
  allowedDomains: ['github.com', '*.npmjs.org'],
  sshAgentSocket: '/tmp/ssh-agent.sock',
};
const base = {
  runId: 'r_0123456789abcdef0123456789abcdef',
  model: 'opus',
  cwd: '/Users/l/.captain/worktrees/t_1',
  capPath: '/Users/l/.captain/bin/capi dir/capi',
  runDir: '/Users/l/.captain/runs/r_01',
  sessionRef: '11111111-2222-3333-4444-555555555555',
  hostEnv: { HOME: '/Users/l', PATH: '/usr/bin:/bin', LANG: '', CLAUDE_CODE_ENTRYPOINT: 'x', USER: 'l' },
  captainEnv: { CAPTAIN_RUN_ID: 'r_01', CAPTAIN_SOCK: '/Users/l/.captain/captaind.sock' },
};
const specs: Record<string, any> = {
  worker: {
    ...base,
    role: 'worker',
    brief: '实现登录页面，包括表单校验和错误提示。',
    effort: 'high',
    sandbox,
    policy: {
      allowRules: ['Read', 'Bash(capi:*)'],
      denyRules: ['Bash(git push --force:*)'],
      disallowedTools: ['WebSearch'],
      localBinding: true,
      mcpServers: { jira: { type: 'http', url: 'http://127.0.0.1:1/jira' }, slack: { command: 'x' }, docs: {} },
      mcpAutoApprove: { slack: true, jira: ['search', 'get'] },
    },
  },
  captain: {
    ...base,
    role: 'captain',
    brief: 'Plan the release.',
    sandbox: { ...sandbox, gitCommonDir: undefined, pushDirs: undefined, sshAgentSocket: undefined },
    policy: {
      allowedTools: ['Read', 'Glob', 'Bash'],
      allowRules: ['Bash(capi:*)'],
      appendPrompt: 'Skills live in /Users/l/.captain/skills.',
      replyLanguage: 'zh',
      maxBudgetUsd: 2.5,
      maxTurns: 40,
      noUserMcp: false,
      loadUserSettings: true,
      permissionMode: 'dontAsk',
    },
  },
  captainResume: {
    ...base,
    role: 'captain',
    brief: 'Plan the release.',
    resume: { note: 'You were restarted.' },
    policy: { replyLanguage: 'en', maxBudgetUsd: 3 },
  },
  captainTerminal: { ...base, role: 'captain', brief: '', resume: {}, interactive: true, policy: {} },
  leader: {
    ...base,
    role: 'leader',
    brief: 'Lead the subtree.',
    sandbox,
    policy: { readOnlyCwd: true, sandboxAutoAllow: false, sandboxEscape: false, permissionMode: 'dontAsk' },
  },
  verifier: {
    ...base,
    role: 'verifier',
    brief: 'Check the task.',
    sandbox,
    policy: { localBinding: true, sandboxEscape: false },
  },
  plainWorker: { ...base, role: 'worker', place: 'plain', brief: 'Write a report.', policy: {} },
  plainLeader: { ...base, role: 'leader', place: 'plain', brief: 'Lead.', agentPath: '/opt/claude', policy: {} },
};
const plans: Record<string, unknown> = {};
for (const [name, spec] of Object.entries(specs)) plans[name] = rustOnly(claudeCodeAdapter.plan(spec));

const tooLong = (() => {
  try {
    claudeCodeAdapter.plan({ ...base, role: 'worker', brief: 'x', policy: {}, runDir: '/' + 'd'.repeat(100) });
    return null;
  } catch (e) {
    return (e as Error).message;
  }
})();

const run = (state: string, plan: any) => ({ run: { id: base.runId, state }, plan });
const sends: Record<string, unknown> = {};
for (const name of ['worker', 'captain']) {
  const ctx = run('idle', plans[name]) as any;
  sends[name] = {
    user: claudeCodeAdapter.send(ctx, 'hello\nworld \u001b[201~ done', 'm_1', 'user'),
    relay: claudeCodeAdapter.send(ctx, '[agent] run ended', 'm_2', 'relay'),
    interrupt: claudeCodeAdapter.interrupt(ctx),
    exit: claudeCodeAdapter.exit(ctx),
  };
}
const approvals = {
  allow: claudeCodeAdapter.approvalReply!({ allow: true }),
  deny: claudeCodeAdapter.approvalReply!({ allow: false }),
  denyWhy: claudeCodeAdapter.approvalReply!({ allow: false, message: 'not now' }),
};

const hook = (name: string, data: unknown) => ({ source: 'hook', name, data });
const stream = (data: unknown) => ({ source: 'stream', name: 'line', data });
const screen = (lines: string[]) => ({
  source: 'screen',
  name: 'probe',
  data: { lines, cursor: { row: 0, col: 0 }, cols: 80, rows: 24 },
});
const signals: [string, string, any][] = [
  ['worker', 'starting', hook('SessionStart', { session_id: 's1', source: 'resume' })],
  ['worker', 'starting', hook('SessionStart', { source: 'weird' })],
  ['worker', 'idle', hook('UserPromptSubmit', { prompt: 'do it' })],
  ['worker', 'working', hook('UserPromptSubmit', { prompt: 42 })],
  ['worker', 'working', hook('UserPromptSubmit', { session_id: 5, prompt: 'x' })],
  ['worker', 'working', hook('UserPromptSubmit', 'not an object')],
  [
    'worker',
    'working',
    hook('PostToolUse', {
      tool_name: 'Bash',
      tool_input: { command: 'gh pr create --fill\n  --draft', description: 'open PR' },
      tool_response: { stdout: 'https://github.com/o/r/pull/12\nhttps://github.com/o/r/pull/12 again', stderr: '' },
      tool_use_id: 'tu_1',
    }),
  ],
  ['worker', 'working', hook('PostToolUse', { tool_name: 'Edit', tool_input: { file_path: '/a/b.ts', old_string: 'a', new_string: 'b' }, tool_response: { success: false } })],
  ['worker', 'working', hook('PostToolUse', { tool_name: 'Read', tool_input: { file_path: '/a/中文.md' }, tool_response: null })],
  ['worker', 'working', hook('PostToolUse', { tool_name: 'TodoWrite', tool_input: { todos: [] }, tool_response: [{ text: 'ok' }] })],
  ['worker', 'working', hook('PostToolUse', { tool_name: 'Bash', tool_input: { command: 'y'.repeat(300) } })],
  [
    'worker',
    'working',
    hook('PostToolUseFailure', {
      tool_name: 'Bash',
      tool_input: { command: 'curl https://example.com' },
      error: 'Exit code 6\n<sandbox_violations> deny network-outbound example.com:443 </sandbox_violations>',
      tool_use_id: 'tu_2',
    }),
  ],
  ['worker', 'idle', hook('Notification', { message: 'Claude needs your permission for network access', notification_type: 'permission_prompt' })],
  ['worker', 'idle', hook('Notification', { message: 'Claude needs your permission for network access', notification_type: 'permission_prompt' })],
  ['worker', 'idle', hook('Notification', { message: 'waiting', notification_type: 'idle_prompt' })],
  ['worker', 'working', hook('PostToolUseFailure', { tool_name: 'Read', tool_input: { file_path: '/x' }, error: '' })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'Write', tool_input: { file_path: '/a/big.txt', content: long + '\n\n' } })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'Bash', tool_input: { command: 'ls', dangerouslyDisableSandbox: true }, tool_use_id: 'tu_3' })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'Bash', tool_input: { command: 'rm -rf build', description: 'clean' } })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'Edit', tool_input: { file_path: '/a.ts', old_string: 'x\ny', new_string: 'z' } })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'MultiEdit', tool_input: { file_path: '/a.ts', edits: [{ old_string: 'a', new_string: 'b' }, { old_string: 'c', new_string: 'd' }] } })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'mcp__jira__create', tool_input: { title: '中文', n: 1.5, nested: { b: [1, 2], a: null } } })],
  ['worker', 'working', hook('PermissionRequest', { tool_name: 'NotebookEdit', tool_input: { notebook_path: '/n.ipynb', new_source: 'print(1)' } })],
  ['worker', 'working', hook('PermissionRequest', { tool_input: { command: 'x' } })],
  ['worker', 'working', hook('Stop', { last_assistant_message: 'Done.', background_tasks: [{}] })],
  ['worker', 'working', hook('Stop', {})],
  ['worker', 'working', hook('Stop', { background_tasks: 'no' })],
  ['worker', 'working', hook('StopFailure', { error_type: 'rate_limit', message: 'slow down' })],
  ['worker', 'working', hook('StopFailure', { error: { status: 401 } })],
  ['worker', 'working', hook('StopFailure', { error: 'API Error: 529' })],
  ['worker', 'working', hook('StopFailure', { error: 'something' })],
  ['worker', 'working', hook('StopFailure', {})],
  ['worker', 'working', hook('Interrupt', {})],
  ['worker', 'idle', hook('SessionEnd', { reason: 'prompt_input_exit' })],
  ['worker', 'idle', hook('SessionEnd', 'garbage')],
  ['worker', 'idle', hook('statusline', { cost: { total_cost_usd: 0.42 }, context_window: { total_input_tokens: 12000, context_window_size: 200000, used_percentage: 6 } })],
  ['worker', 'idle', hook('statusline', { model: {} })],
  ['worker', 'idle', hook('statusline', { cost: { total_cost_usd: -1 } })],
  ['worker', 'idle', hook('SomethingNew', {})],
  ['worker', 'starting', screen(['', 'Do you trust the files in this folder?', '❯ 1. Yes, proceed'])],
  ['worker', 'starting', screen(['│ > '])],
  ['captain', 'working', stream({ type: 'system', subtype: 'init' })],
  [
    'captain',
    'working',
    stream({
      type: 'assistant',
      message: {
        model: 'claude-opus',
        usage: { input_tokens: 10, cache_creation_input_tokens: 2000, cache_read_input_tokens: 30000 },
        content: [{ type: 'text', text: 'Reading the README.' }, { type: 'tool_use', name: 'Read' }, { type: 'text', text: '' }],
      },
    }),
  ],
  ['captain', 'working', stream({ type: 'assistant', parent_tool_use_id: 'tu_9', message: { usage: { input_tokens: 5 }, content: [{ type: 'text', text: 'sub' }] } })],
  ['captain', 'working', stream({ type: 'result', subtype: 'success', total_cost_usd: 0.12, modelUsage: { 'claude-haiku': { contextWindow: 100000 }, 'claude-opus': { contextWindow: 200000 } } })],
  ['captain', 'working', stream({ type: 'result', subtype: 'success', total_cost_usd: 0.2, modelUsage: { 'claude-opus': { contextWindow: 200000 } } })],
  ['captain', 'working', stream({ type: 'assistant', message: { content: 'nope' } })],
];
const translate = signals.map(([plan, state, raw]) => ({
  plan,
  state,
  raw,
  events: claudeCodeAdapter.translate(raw, run(state, plans[plan]) as any),
}));

const prompts = [
  { screen: { lines: ['', '│ > Try "fix lint"'], cursor: { row: 1, col: 4 }, cols: 80, rows: 24 } },
  { screen: { lines: ['│ > hi'], cursor: { row: 0, col: 6 }, cols: 80, rows: 24 } },
  { screen: { lines: ['Esc to cancel', '> '], cursor: { row: 1, col: 2 }, cols: 80, rows: 24 } },
  { screen: { lines: ['❯ '], cursor: { row: 3, col: 2 }, cols: 80, rows: 24 } },
].map((p) => ({ ...p, atPrompt: claudeCodeAdapter.isAtInputPrompt(p.screen) }));

console.log(JSON.stringify({ specs, plans, tooLong, sends, approvals, translate, prompts }, null, 2));
