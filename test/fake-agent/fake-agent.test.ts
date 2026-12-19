import { spawn } from 'node:child_process';
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { connect } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { FAKE_AGENT } from '../blackbox/harness.ts';
import { parseClaudeArgs } from './claude-args.ts';
import { parseScript } from './script.ts';

const EVENTS = [
  'SessionStart',
  'UserPromptSubmit',
  'PreToolUse',
  'PostToolUse',
  'PostToolUseFailure',
  'Notification',
  'Stop',
  'Interrupt',
  'SessionEnd',
];

interface Run {
  code: number | null;
  signal: string | null;
  stdout: string;
  hooks: Record<string, unknown>[];
  log: { t: string; [k: string]: unknown }[];
  dir: string;
}

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

/**
 * Run the fake agent the way the daemon runs claude: argv, a --settings file whose hooks record
 * every payload, stdin lines. `during` gets a chance to talk to it while it runs.
 */
async function runAgent(opts: {
  script: string;
  args?: string[];
  stdin?: string[];
  keepStdinOpen?: boolean;
  matcher?: string;
  during?: (dir: string) => Promise<void>;
  /** Extra environment; `{dir}` in a value is the run's directory. */
  env?: Record<string, string>;
  /** Headless: write an interrupt control_request this long after `during`, then close stdin. */
  interruptAfterMs?: number;
}): Promise<Run> {
  // realpath: on macOS tmpdir() is under /var, a symlink to /private/var, and cwd is reported resolved.
  const dir = realpathSync(mkdtempSync(join(tmpdir(), 'fa-')));
  dirs.push(dir);
  const rec = join(dir, 'hooks.jsonl');
  const hooks = Object.fromEntries(
    EVENTS.map((e) => [
      e,
      [
        {
          ...(opts.matcher && e.includes('ToolUse') ? { matcher: opts.matcher } : {}),
          hooks: [{ type: 'command', command: `line=$(cat); printf "%s\\n" "$line" >> ${rec}` }],
        },
      ],
    ]),
  );
  writeFileSync(join(dir, 'settings.json'), JSON.stringify({ hooks }));
  writeFileSync(join(dir, 'script.yaml'), opts.script);
  const child = spawn(
    process.execPath,
    [
      FAKE_AGENT,
      '--session-id',
      'a0a0a0a0-0000-4000-8000-000000000000',
      '--settings',
      join(dir, 'settings.json'),
      '--script',
      join(dir, 'script.yaml'),
      ...(opts.args ?? []),
    ],
    {
      cwd: dir,
      env: {
        ...process.env,
        FAKE_AGENT_LOG: join(dir, 'log.jsonl'),
        ...Object.fromEntries(
          Object.entries(opts.env ?? {}).map(([k, v]) => [k, v.replaceAll('{dir}', dir)]),
        ),
      },
      stdio: ['pipe', 'pipe', 'inherit'],
    },
  );
  let stdout = '';
  child.stdout.on('data', (d: Buffer) => (stdout += d.toString()));
  for (const line of opts.stdin ?? []) child.stdin.write(`${line}\n`);
  const done = new Promise<{ code: number | null; signal: string | null }>((r) =>
    child.on('exit', (code, signal) => {
      r({ code, signal });
    }),
  );
  if (opts.during) await opts.during(dir);
  if (opts.interruptAfterMs !== undefined) {
    await new Promise((r) => setTimeout(r, opts.interruptAfterMs));
    child.stdin.write(
      `${JSON.stringify({ type: 'control_request', request_id: 'i1', request: { subtype: 'interrupt' } })}\n`,
    );
    await new Promise((r) => setTimeout(r, 300));
    child.stdin.end();
  }
  if (!opts.keepStdinOpen) child.stdin.end();
  const { code, signal } = await done;
  const jsonl = (p: string) =>
    existsSync(p)
      ? readFileSync(p, 'utf8')
          .split('\n')
          .filter((l) => l.trim())
          .map((l) => JSON.parse(l) as Record<string, unknown>)
      : [];
  return {
    code,
    signal,
    stdout,
    hooks: jsonl(rec),
    log: jsonl(join(dir, 'log.jsonl')) as Run['log'],
    dir,
  };
}

const events = (r: Run) => r.hooks.map((h) => h['hook_event_name']);

async function until(cond: () => boolean, ms = 5000): Promise<void> {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error('timed out waiting');
    await new Promise((r) => setTimeout(r, 20));
  }
}

describe('fake agent', () => {
  test('a session: SessionStart, the prompt as first turn, Stop, /exit → SessionEnd', async () => {
    const r = await runAgent({
      script: '- stop: "All done."',
      args: ['--', 'fix the bug'],
      stdin: ['/exit'],
    });
    expect(r.code).toBe(0);
    expect(events(r)).toEqual(['SessionStart', 'UserPromptSubmit', 'Stop', 'SessionEnd']);
    const [start, prompt, stop, end] = r.hooks;
    expect(start).toMatchObject({
      session_id: 'a0a0a0a0-0000-4000-8000-000000000000',
      source: 'startup',
      cwd: r.dir,
    });
    expect(start?.['transcript_path']).toEqual(expect.any(String));
    expect(prompt).toMatchObject({ prompt: 'fix the bug', permission_mode: 'default' });
    expect(stop).toMatchObject({ last_assistant_message: 'All done.', stop_hook_active: false });
    expect(end).toMatchObject({ reason: 'prompt_input_exit' });
    expect(r.stdout).toContain('All done.');
  });

  test('FAKE_AGENT_CLAUDE_LOG=1: a Claude-shaped transcript where Claude keeps it', async () => {
    const r = await runAgent({
      script: '- print: looking\n- sh: "false"\n- stop: "Done."',
      args: ['--', 'fix it'],
      stdin: ['/exit'],
      env: { FAKE_AGENT_CLAUDE_LOG: '1', CLAUDE_CONFIG_DIR: '{dir}/claude' },
    });
    expect(r.code).toBe(0);
    const project = r.dir.replace(/[^a-zA-Z0-9]/g, '-');
    const path = join(
      r.dir,
      'claude',
      'projects',
      project,
      'a0a0a0a0-0000-4000-8000-000000000000.jsonl',
    );
    const lines = readFileSync(path, 'utf8')
      .trim()
      .split('\n')
      .map((l) => JSON.parse(l) as Record<string, unknown>);
    const kinds = lines.map((l) => {
      const m = l['message'] as { content: unknown; stop_reason?: string | null };
      const c = Array.isArray(m.content) ? (m.content[0] as { type: string }).type : 'prompt';
      return `${String(l['type'])}:${c}:${m.stop_reason ?? ''}`;
    });
    expect(kinds).toEqual([
      'user:prompt:',
      'assistant:text:',
      'assistant:tool_use:tool_use',
      'user:tool_result:',
      'assistant:text:end_turn',
    ]);
    expect(lines[3]).toMatchObject({
      message: { content: [{ is_error: true }] },
      sessionId: 'a0a0a0a0-0000-4000-8000-000000000000',
      cwd: r.dir,
    });
    expect(lines.every((l) => typeof l['timestamp'] === 'string')).toBe(true);
  });

  test('tools: PreToolUse/PostToolUse around a real command; matcher filters by tool name', async () => {
    const r = await runAgent({
      script:
        '- sh: echo hello-from-tool\n- tool: { name: Read, input: { file_path: x } }\n- exit: 0',
      matcher: 'Bash',
    });
    expect(events(r)).toEqual(['SessionStart', 'PreToolUse', 'PostToolUse', 'SessionEnd']);
    expect(r.hooks[2]).toMatchObject({
      tool_name: 'Bash',
      tool_response: { stdout: 'hello-from-tool', interrupted: false },
    });
    expect(r.hooks[2]?.['tool_use_id']).toBe(r.hooks[1]?.['tool_use_id']);
    expect(r.stdout).toContain('hello-from-tool');
  });

  test('a failed command fires PostToolUseFailure, not PostToolUse', async () => {
    const r = await runAgent({ script: '- sh: echo boom >&2; exit 3\n- exit: 0' });
    expect(events(r)).toEqual(['SessionStart', 'PreToolUse', 'PostToolUseFailure', 'SessionEnd']);
    expect(r.hooks[2]).toMatchObject({
      tool_name: 'Bash',
      error: 'Exit code 3\nboom',
      is_interrupt: false,
    });
  });

  test('wait_input and branch: messages on the inbox socket count like typed ones', async () => {
    const script = [
      '- wait_input: { contains: "CI failed" }',
      '- branch:',
      '    cases:',
      '      - { contains: "fix", steps: [ { stop: "fixing" } ] }',
      '    default: [ { stop: "ignoring" } ]',
      '- exit: 0',
    ].join('\n');
    const r = await runAgent({
      script,
      args: ['--messaging-socket-path', 'inbox.sock'],
      keepStdinOpen: true,
      during: async (dir) => {
        const path = join(dir, 'inbox.sock');
        await until(() => existsSync(path));
        const send = (content: string) =>
          new Promise<void>((res) => {
            const s = connect(path, () => {
              s.end(
                `${JSON.stringify({ type: 'user', session_id: 'x', message: { role: 'user', content }, msg_id: 'm' })}\n`,
                res,
              );
            });
          });
        await send('hello there'); // not what it waits for: answered with an empty turn
        await send('CI failed on main');
        await send('please fix it');
      },
    });
    expect(r.code).toBe(0);
    expect(
      r.hooks.filter((h) => h['hook_event_name'] === 'UserPromptSubmit').map((h) => h['prompt']),
    ).toEqual(['hello there', 'CI failed on main', 'please fix it']);
    expect(
      r.hooks
        .filter((h) => h['hook_event_name'] === 'Stop')
        .map((h) => h['last_assistant_message']),
    ).toEqual(['ok', 'fixing']);
    expect(r.log.filter((e) => e.t === 'input').map((e) => e['via'])).toEqual([
      'socket',
      'socket',
      'socket',
    ]);
  });

  test('permission dialog raises Notification and Enter approves; "2" declines', async () => {
    const script = '- permission: { tool: Bash }\n- permission: { tool: Write }\n- exit: 0';
    const r = await runAgent({ script, stdin: ['', '2'] });
    // Notification is fired without waiting, as Claude does, and each hook is its own process, so
    // its line can land after a later awaited hook: check the awaited order and the count apart.
    expect(events(r).filter((e) => e !== 'Notification')).toEqual([
      'SessionStart',
      'PreToolUse',
      'PostToolUse',
      'SessionEnd',
    ]);
    const notifications = r.hooks.filter((h) => h['hook_event_name'] === 'Notification');
    expect(notifications).toHaveLength(2);
    for (const n of notifications)
      expect(n).toMatchObject({ notification_type: 'permission_prompt' });
    expect(r.log.filter((e) => e.t === 'permission').map((e) => e['approved'])).toEqual([
      true,
      false,
    ]);
    expect(r.stdout).toContain('Do you want to proceed?');
  });

  test('trust dialog: Enter takes the default "No, exit", like Claude (spike §8)', async () => {
    const r = await runAgent({ script: '- trust_dialog: {}\n- stop: never', stdin: [''] });
    expect(r.code).toBe(1);
    expect(r.stdout).toContain("isn't trusted");
    expect(events(r)).not.toContain('Stop');
    const ok = await runAgent({
      script: '- trust_dialog: {}\n- stop: trusted\n- exit: 0',
      stdin: ['2'],
    });
    expect(ok.code).toBe(0);
    expect(ok.stdout).toContain('trusted');
  });

  test('crash dies without SessionEnd; spawn_detached leaves a logged process behind', async () => {
    const r = await runAgent({ script: '- spawn_detached: sleep 30\n- crash: { code: 3 }' });
    expect(r.code).toBe(3);
    expect(events(r)).toEqual(['SessionStart']);
    const spawned = r.log.find((e) => e.t === 'spawned');
    const pid = spawned?.['pid'];
    expect(typeof pid).toBe('number');
    expect(() => process.kill(pid as number, 0)).not.toThrow();
    process.kill(pid as number, 'SIGKILL');
  });

  test('SIGHUP ends the session unless the script ignores it', async () => {
    const hup = async (script: string): Promise<Run> =>
      runAgent({
        script,
        keepStdinOpen: true,
        during: async (dir) => {
          await until(
            () =>
              existsSync(join(dir, 'log.jsonl')) &&
              readFileSync(join(dir, 'log.jsonl'), 'utf8').includes('SessionStart'),
          );
          const start = JSON.parse(
            readFileSync(join(dir, 'log.jsonl'), 'utf8').split('\n')[0] ?? '{}',
          ) as { pid: number };
          process.kill(start.pid, 'SIGHUP');
          if (script.includes('ignore')) {
            await new Promise((r) => setTimeout(r, 200));
            process.kill(start.pid, 'SIGTERM');
          }
        },
      });
    const dies = await hup('steps: []');
    expect(dies.code).toBe(129);
    expect(events(dies).at(-1)).toBe('SessionEnd');
    const survives = await hup('on_sighup: ignore\nsteps: []');
    expect(survives.code).toBe(143);
    expect(survives.log.filter((e) => e.t === 'signal').map((e) => e['signal'])).toEqual([
      'SIGHUP',
      'SIGTERM',
    ]);
  });
});

describe('fake agent parsing', () => {
  test('claude argv: variadic --allowedTools swallows an unguarded prompt (spike §4)', () => {
    expect(parseClaudeArgs(['--allowedTools', 'Bash', 'Read', 'do it']).prompt).toBeNull();
    const ok = parseClaudeArgs([
      '--allowedTools',
      'Bash',
      'Read',
      '--model',
      'haiku',
      '--',
      'do it',
    ]);
    expect(ok).toMatchObject({
      prompt: 'do it',
      model: 'haiku',
      other: { '--allowedTools': 'Bash Read' },
    });
    expect(parseClaudeArgs(['--resume', 'abc', '--settings={"hooks":{}}'])).toMatchObject({
      resume: 'abc',
      settings: '{"hooks":{}}',
    });
  });

  describe('headless (-p stream-json)', () => {
    const HEADLESS = [
      '-p',
      '--input-format',
      'stream-json',
      '--output-format',
      'stream-json',
      '--verbose',
    ];
    const user = (content: string) =>
      JSON.stringify({ type: 'user', message: { role: 'user', content } });
    const lines = (r: Run) =>
      r.stdout
        .split('\n')
        .filter((l) => l.trim())
        .map((l) => JSON.parse(l) as Record<string, unknown>);

    test('stdin messages are turns: init, assistant text and tool calls, one result each; EOF exits 1', async () => {
      const r = await runAgent({
        script: ['- print: Looking.', '- sh: echo from-tool', '- stop: First answer.'].join('\n'),
        args: HEADLESS,
        stdin: [user('plan the work'), user('and then?')],
      });
      // Claude -p exits 1 when its stdin closes (spike §3).
      expect(r.code).toBe(1);
      const out = lines(r);
      expect(out[0]).toMatchObject({
        type: 'system',
        subtype: 'init',
        session_id: 'a0a0a0a0-0000-4000-8000-000000000000',
      });
      const types = out.map((l) => l['type']);
      expect(types).toEqual([
        'system',
        'assistant', // Looking.
        'assistant', // tool_use
        'user', // tool_result
        'assistant', // First answer.
        'result',
        'assistant', // idle reply
        'result',
      ]);
      expect(out[5]).toMatchObject({ subtype: 'success', result: 'First answer.' });
      expect(out[7]).toMatchObject({ result: 'ok' });
      // Cumulative, like Claude's.
      expect(Number(out[7]?.['total_cost_usd'])).toBeGreaterThan(
        Number(out[5]?.['total_cost_usd']),
      );
      expect(events(r)).toEqual([
        'SessionStart',
        'UserPromptSubmit',
        'PreToolUse',
        'PostToolUse',
        'Stop',
        'UserPromptSubmit',
        'Stop',
        'SessionEnd',
      ]);
      expect(r.hooks[1]).toMatchObject({ prompt: 'plan the work' });
    });

    test('reply template answers each message after the steps', async () => {
      const r = await runAgent({
        script: 'reply: "got: {input}"\nsteps: []',
        args: HEADLESS,
        stdin: [user('one'), user('two')],
      });
      const results = lines(r).filter((l) => l['type'] === 'result');
      expect(results.map((l) => l['result'])).toEqual(['got: one', 'got: two']);
    });

    test('an interrupt control_request ends the turn with error_during_execution', async () => {
      const r = await runAgent({
        script: ['- sleep: 10s', '- stop: never'].join('\n'),
        args: HEADLESS,
        keepStdinOpen: true,
        during: async (dir) => {
          await until(
            () =>
              existsSync(join(dir, 'log.jsonl')) &&
              readFileSync(join(dir, 'log.jsonl'), 'utf8').includes('"t":"input"'),
          );
        },
        stdin: [user('long job')],
        interruptAfterMs: 300,
      });
      const out = lines(r);
      expect(out.find((l) => l['type'] === 'control_response')).toBeDefined();
      expect(out.find((l) => l['type'] === 'result')).toMatchObject({
        subtype: 'error_during_execution',
      });
      expect(events(r)).toContain('Interrupt');
      expect(out.some((l) => JSON.stringify(l).includes('never'))).toBe(false);
    });
  });

  test('scripts: a bare list is the steps; unknown steps are rejected with the location', () => {
    expect(parseScript('- print: hi', 'x').steps).toEqual([{ print: 'hi' }]);
    expect(parseScript('end: exit', 'x')).toMatchObject({ end: 'exit', prompt: '> ', steps: [] });
    expect(() => parseScript('- fly: away', 'bad.yaml')).toThrow(/bad\.yaml/);
  });

  test('every bundled script parses', () => {
    for (const name of ['complete-task', 'idle']) {
      const text = readFileSync(join(FAKE_AGENT, '..', 'scripts', `${name}.yaml`), 'utf8');
      expect(() => parseScript(text, name)).not.toThrow();
    }
  });
});
