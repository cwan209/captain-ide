#!/usr/bin/env node
// The fake agent (docs/TECH_DESIGN.md §17.3): plays Claude Code from a YAML script, no LLM.
// Run it the way the daemon runs claude: `node test/fake-agent/main.ts --session-id … --settings … -- "<brief>"`.
// It is standalone on purpose (node: modules, yaml, zod): it must not know Captain's internals.
import { spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from 'node:fs';
import { createServer, type Server } from 'node:net';
import { tmpdir } from 'node:os';
import { dirname, isAbsolute, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { type ClaudeArgs, parseClaudeArgs } from './claude-args.ts';
import { commandsFor, loadSettings, runHook, type Settings } from './hooks.ts';
import { durationMs, parseScript, type Script, type Step } from './script.ts';

const HERE = dirname(fileURLToPath(import.meta.url));

interface Input {
  text: string;
  via: 'prompt' | 'stdin' | 'socket';
}

/** Thrown to unwind the script and end the session cleanly. */
class ExitRequest extends Error {
  readonly code: number;
  readonly reason: string;
  constructor(code: number, reason = 'prompt_input_exit') {
    super(`exit ${code}`);
    this.code = code;
    this.reason = reason;
  }
}

class FakeAgent {
  private readonly inputs: Input[] = [];
  private waiter: (() => void) | null = null;
  private stdinBuf = '';
  private inbox: Server | null = null;
  private lastMessage = '';
  private exiting = false;
  private stdinEnded = false;
  private readonly args: ClaudeArgs;
  private readonly script: Script;
  private readonly settings: Settings;
  readonly sessionId: string;
  readonly logPath: string | null;

  // No parameter properties: Node runs this file with type stripping only.
  constructor(args: ClaudeArgs, script: Script, settings: Settings) {
    this.args = args;
    this.script = script;
    this.settings = settings;
    this.sessionId = args.resume ?? args.sessionId ?? randomUUID();
    const env = process.env;
    this.logPath =
      env['FAKE_AGENT_LOG'] ??
      (env['FAKE_AGENT_LOG_DIR']
        ? join(env['FAKE_AGENT_LOG_DIR'], `${this.sessionId}.jsonl`)
        : null);
  }

  /** Structured record of what happened, for black-box assertions and invariants (§17.5). */
  log(entry: Record<string, unknown>): void {
    if (!this.logPath) return;
    mkdirSync(dirname(this.logPath), { recursive: true });
    appendFileSync(
      this.logPath,
      `${JSON.stringify({ ts: Date.now(), pid: process.pid, ...entry })}\n`,
    );
  }

  out(text: string): void {
    process.stdout.write(text.replace(/\r?\n/g, '\r\n'));
  }

  private transcriptPath(): string {
    return join(tmpdir(), 'fake-agent-transcripts', `${this.sessionId}.jsonl`);
  }

  /** Runs the hooks for an event; returns their stdout, which some events read as a decision. */
  async hook(event: string, extra: Record<string, unknown> = {}): Promise<string[]> {
    const payload = {
      session_id: this.sessionId,
      transcript_path: this.transcriptPath(),
      cwd: process.cwd(),
      hook_event_name: event,
      ...extra,
    };
    const toolName = typeof extra['tool_name'] === 'string' ? extra['tool_name'] : undefined;
    const outs: string[] = [];
    for (const { command, timeoutMs } of commandsFor(this.settings, event, toolName)) {
      const r = await runHook(command, payload, {
        cwd: process.cwd(),
        env: { ...process.env, CLAUDE_PROJECT_DIR: process.cwd() },
        timeoutMs,
      });
      this.log({ t: 'hook', event, command, exitCode: r.exitCode, timedOut: r.timedOut, payload });
      outs.push(r.stdout);
    }
    if (commandsFor(this.settings, event, toolName).length === 0)
      this.log({ t: 'hook', event, command: null, payload });
    return outs;
  }

  // --- input ---------------------------------------------------------------------------------

  private push(input: Input): void {
    this.log({ t: 'input', text: input.text, via: input.via });
    this.inputs.push(input);
    const w = this.waiter;
    this.waiter = null;
    w?.();
  }

  listen(): void {
    process.stdin.setEncoding('utf8');
    process.stdin.on('data', (chunk: string) => {
      this.stdinBuf += chunk;
      const parts = this.stdinBuf.split(/\r\n|\r|\n/);
      this.stdinBuf = parts.pop() ?? '';
      for (const line of parts) this.push({ text: line, via: 'stdin' });
    });
    process.stdin.on('end', () => {
      // Pipes, not a terminal (tests): finish what was typed, then exit like Claude at EOF.
      this.stdinEnded = true;
      const w = this.waiter;
      this.waiter = null;
      w?.();
    });

    const path = this.args.messagingSocketPath;
    if (path) {
      if (existsSync(path)) unlinkSync(path);
      this.inbox = createServer((sock) => {
        let buf = '';
        sock.setEncoding('utf8');
        sock.on('data', (chunk: string) => {
          buf += chunk;
          const lines = buf.split('\n');
          buf = lines.pop() ?? '';
          for (const line of lines) {
            if (!line.trim()) continue;
            try {
              const frame = JSON.parse(line) as { type?: unknown; message?: { content?: unknown } };
              if (frame.type === 'user' && typeof frame.message?.content === 'string') {
                this.push({ text: frame.message.content, via: 'socket' });
              }
            } catch {
              this.log({ t: 'bad_inbox_frame', line });
            }
          }
        });
      });
      this.inbox.listen(path);
    }
  }

  /** Next input, consumed. UserPromptSubmit fires as Claude would when a turn begins. */
  async nextInput(timeoutMs?: number): Promise<Input | null> {
    for (;;) {
      const next = this.inputs.shift();
      if (next) {
        if (next.text.trim() === '/exit') {
          throw new ExitRequest(0);
        }
        if (this.script.auto_hooks)
          await this.hook('UserPromptSubmit', { prompt: next.text, permission_mode: 'default' });
        return next;
      }
      if (this.noMoreInput()) throw new ExitRequest(0, 'other');
      const arrived = await new Promise<boolean>((res) => {
        const timer =
          timeoutMs === undefined
            ? null
            : setTimeout(() => {
                res(false);
              }, timeoutMs);
        this.waiter = () => {
          if (timer) clearTimeout(timer);
          res(true);
        };
      });
      if (!arrived) return null;
    }
  }

  private noMoreInput(): boolean {
    return this.stdinEnded && this.inputs.length === 0;
  }

  private async rawInput(): Promise<string> {
    // Dialog answers are keystrokes, not prompts: no UserPromptSubmit.
    for (;;) {
      const next = this.inputs.shift();
      if (next) return next.text;
      if (this.noMoreInput()) throw new ExitRequest(0, 'other');
      await new Promise<void>((res) => (this.waiter = res));
    }
  }

  // --- steps ---------------------------------------------------------------------------------

  async run(): Promise<void> {
    this.log({
      t: 'start',
      args: process.argv.slice(2),
      cwd: process.cwd(),
      runId: process.env['CAPTAIN_RUN_ID'] ?? null,
    });
    // The prompt argument is the first turn, ahead of anything typed meanwhile.
    if (this.args.prompt !== null) this.push({ text: this.args.prompt, via: 'prompt' });
    this.listen();
    mkdirSync(dirname(this.transcriptPath()), { recursive: true });
    writeFileSync(this.transcriptPath(), '', { flag: 'a' });
    if (this.script.auto_hooks) {
      await this.hook('SessionStart', {
        source: this.args.resume ? 'resume' : 'startup',
        model: this.args.model ?? 'fake',
      });
    }
    try {
      // With a prompt, the steps are the answer to it: that turn starts first, as in Claude.
      if (this.args.prompt !== null) await this.nextInput();
      await this.steps(this.script.steps);
      if (this.script.end === 'exit') throw new ExitRequest(0, 'other');
      for (;;) {
        this.out(this.script.prompt);
        const input = await this.nextInput();
        if (input) await this.stop('ok');
      }
    } catch (e) {
      if (e instanceof ExitRequest) await this.shutdown(e.code, e.reason);
      else throw e;
    }
  }

  private async steps(steps: readonly Step[]): Promise<void> {
    for (const step of steps) await this.step(step);
  }

  private async stop(message: string): Promise<void> {
    this.lastMessage = message;
    this.out(`${message}\n`);
    await this.hook('Stop', {
      last_assistant_message: message,
      stop_hook_active: false,
      background_tasks: [],
    });
  }

  private async tool(
    name: string,
    input: Record<string, unknown>,
    run?: string,
    response?: unknown,
  ): Promise<number> {
    // One id for both hooks, as Claude sends it.
    const toolUseId = `toolu_${randomUUID()}`;
    await this.hook('PreToolUse', { tool_name: name, tool_input: input, tool_use_id: toolUseId });
    let exitCode = 0;
    let result: unknown = response ?? {};
    let output = '';
    if (run !== undefined) {
      this.out(`⏺ ${name}(${run})\n`);
      const r = spawnSync('sh', ['-c', run], {
        cwd: process.cwd(),
        env: process.env,
        encoding: 'utf8',
      });
      exitCode = r.status ?? 1;
      if (r.stdout) this.out(r.stdout);
      if (r.stderr) this.out(r.stderr);
      // Claude 2.1.347's Bash response (recorded): output without the trailing newline, no exit code.
      result = {
        stdout: r.stdout.replace(/\n$/, ''),
        stderr: r.stderr.replace(/\n$/, ''),
        interrupted: false,
        isImage: false,
        noOutputExpected: false,
      };
      output = `${r.stderr}${r.stdout}`.replace(/\n$/, '');
      this.log({ t: 'tool', name, run, exitCode, stdout: r.stdout, stderr: r.stderr });
    }
    const base = { tool_name: name, tool_input: input, tool_use_id: toolUseId };
    // A failed call gets PostToolUseFailure instead of PostToolUse (recorded from Claude 2.1.347).
    if (exitCode === 0) await this.hook('PostToolUse', { ...base, tool_response: result });
    else {
      await this.hook('PostToolUseFailure', {
        ...base,
        error: `Exit code ${String(exitCode)}${output === '' ? '' : `\n${output}`}`,
        is_interrupt: false,
      });
    }
    return exitCode;
  }

  private async step(step: Step): Promise<void> {
    if ('print' in step) this.out(`${step.print}\n`);
    else if ('sleep' in step) await sleep(durationMs(step.sleep));
    else if ('emit' in step) await this.hook(step.emit.hook, step.emit.payload ?? {});
    else if ('tool' in step)
      await this.tool(step.tool.name, step.tool.input ?? {}, step.tool.run, step.tool.response);
    else if ('sh' in step) await this.tool('Bash', { command: step.sh }, step.sh);
    else if ('stop' in step) await this.stop(step.stop);
    else if ('wait_input' in step) {
      const { contains, timeout } = step.wait_input;
      const deadline = timeout === undefined ? null : Date.now() + durationMs(timeout);
      this.out(this.script.prompt);
      for (;;) {
        const left = deadline === null ? undefined : Math.max(0, deadline - Date.now());
        const input = await this.nextInput(left);
        if (!input) {
          this.log({ t: 'wait_timeout', contains });
          return;
        }
        if (contains === undefined || input.text.includes(contains)) return;
        // Not what this step waits for: answer it like a short turn and keep waiting.
        await this.stop('ok');
        this.out(this.script.prompt);
      }
    } else if ('branch' in step) {
      this.out(this.script.prompt);
      const input = await this.nextInput();
      const text = input?.text ?? '';
      const hit = step.branch.cases.find((c) => text.includes(c.contains));
      this.log({ t: 'branch', text, matched: hit?.contains ?? null });
      await this.steps(hit?.steps ?? step.branch.default ?? []);
    } else if ('repeat' in step) {
      for (let i = 0; step.repeat.times === undefined || i < step.repeat.times; i++)
        await this.steps(step.repeat.steps);
    } else if ('permission' in step) {
      const { tool, input } = step.permission;
      // Real Claude (2.1.347 on the Mac mini, 12/15): the dialog shows at once, while the
      // PermissionRequest hook still runs. A decision from the hook closes it; with none, the
      // dialog stays for a keystroke. Whichever answers first wins here; whether real Claude
      // agrees when a key comes first is still to be checked there (§17.4).
      this.out(
        `╭────────────────────────────╮\n│ ${tool}\n│ Do you want to proceed?\n│ ❯ 1. Yes\n│   2. No\n╰────────────────────────────╯\n`,
      );
      const pending: { hook: { allow: boolean; message?: string } | 'none' | null } = {
        hook: null,
      };
      void this.hook('PermissionRequest', {
        tool_name: tool,
        tool_input: input ?? {},
        permission_mode: 'default',
      }).then((outs) => {
        pending.hook = decisionOf(outs) ?? 'none';
        const w = this.waiter;
        this.waiter = null;
        w?.();
      });
      void this.hook('Notification', {
        message: `Claude needs your permission to use ${tool}`,
        notification_type: 'permission_prompt',
      });
      let key: string;
      for (;;) {
        const decided = pending.hook;
        if (decided !== null && decided !== 'none') {
          this.log({ t: 'permission', tool, answer: 'hook', approved: decided.allow });
          if (decided.allow) await this.tool(tool, input ?? {});
          else this.out(`Permission denied: ${decided.message ?? ''}\n`);
          return;
        }
        const next = this.inputs.shift();
        if (next) {
          key = next.text;
          break;
        }
        if (this.noMoreInput()) throw new ExitRequest(0, 'other');
        await new Promise<void>((res) => (this.waiter = res));
      }
      // Claude's permission dialog: Enter accepts the highlighted "Yes".
      const answer = key.trim();
      const approved = answer === '' || answer === '1' || answer.toLowerCase() === 'y';
      this.log({ t: 'permission', tool, answer, approved });
      if (approved) await this.tool(tool, input ?? {});
      else this.out('User declined.\n');
    } else if ('trust_dialog' in step) {
      // Spike §8: the default choice is "No, exit". Only "2" (or arrow-down then Enter) trusts.
      this.out(
        `Do you trust the files in this folder?\n${process.cwd()}\n❯ 1. No, exit\n  2. Yes, proceed\n`,
      );
      const answer = await this.rawInput();
      const trusted = answer.trim() === '2' || answer.includes('\x1b[B');
      this.log({ t: 'trust_dialog', answer, trusted });
      if (!trusted) {
        this.out("Claude Code didn't start because this folder isn't trusted.\n");
        await this.shutdown(1, 'other');
      }
    } else if ('spawn_detached' in step) {
      const child = spawn('sh', ['-c', step.spawn_detached], { detached: true, stdio: 'ignore' });
      child.unref();
      this.log({ t: 'spawned', pid: child.pid ?? null, command: step.spawn_detached });
    } else if ('git' in step) {
      const g = step.git;
      const cmd = [
        `git add ${g.add ?? '-A'}`,
        `git commit -q -m ${shellQuote(g.commit)}`,
        ...(g.push ? ['git push -q'] : []),
      ].join(' && ');
      await this.tool('Bash', { command: cmd }, cmd);
    } else if ('exit' in step) {
      throw new ExitRequest(step.exit);
    } else {
      // crash: no SessionEnd, no cleanup, like a real crash.
      this.log({ t: 'crash', ...step.crash });
      if (step.crash.signal) process.kill(process.pid, step.crash.signal);
      process.exit(step.crash.code ?? 1);
    }
  }

  async shutdown(code: number, reason: string): Promise<never> {
    if (!this.exiting) {
      this.exiting = true;
      if (this.script.auto_hooks) await this.hook('SessionEnd', { reason });
      this.inbox?.close();
      this.log({ t: 'exit', code, reason, lastMessage: this.lastMessage });
    }
    process.exit(code);
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

function shellQuote(s: string): string {
  return `'${s.replace(/'/g, `'\\''`)}'`;
}

export function resolveScript(name: string | null): { text: string; source: string } {
  if (name === null) return { text: 'steps: []', source: '(default: idle)' };
  const dir = process.env['FAKE_AGENT_SCRIPTS_DIR'] ?? join(HERE, 'scripts');
  const candidates = isAbsolute(name)
    ? [name]
    : [resolve(name), join(dir, name), join(dir, `${name}.yaml`)];
  const path = candidates.find((p) => existsSync(p));
  if (!path)
    throw new Error(`fake-agent: script not found: ${name} (looked in ${candidates.join(', ')})`);
  return { text: readFileSync(path, 'utf8'), source: path };
}

async function main(): Promise<void> {
  const args = parseClaudeArgs(process.argv.slice(2));
  if (args.print) {
    // Headless stream-json mode (Captain, verifier) arrives with the Captain dock tests (M2).
    process.stderr.write('fake-agent: -p (headless) is not implemented yet\n');
    process.exit(2);
  }
  // Scripts call helpers next to this file (jget.ts) through $FAKE_AGENT_DIR.
  process.env['FAKE_AGENT_DIR'] = HERE;
  const { text, source } = resolveScript(args.script ?? process.env['FAKE_AGENT_SCRIPT'] ?? null);
  const agent = new FakeAgent(args, parseScript(text, source), loadSettings(args.settings));
  const onSignal = (sig: NodeJS.Signals): void => {
    agent.log({ t: 'signal', signal: sig });
    if (sig === 'SIGHUP' && parseScript(text, source).on_sighup === 'ignore') return;
    void agent.shutdown(sig === 'SIGHUP' ? 129 : 143, 'other');
  };
  process.on('SIGHUP', onSignal);
  process.on('SIGTERM', onSignal);
  process.on('SIGINT', onSignal);
  await agent.run();
}

await main();

/** The first PermissionRequest decision among hook outputs, as Claude reads it. */
function decisionOf(outs: readonly string[]): { allow: boolean; message?: string } | null {
  for (const out of outs) {
    try {
      const parsed = JSON.parse(out) as {
        hookSpecificOutput?: { decision?: { behavior?: unknown; message?: unknown } };
      };
      const d = parsed.hookSpecificOutput?.decision;
      if (d?.behavior === 'allow') return { allow: true };
      if (d?.behavior === 'deny') {
        return typeof d.message === 'string'
          ? { allow: false, message: d.message }
          : { allow: false };
      }
    } catch {
      /* not JSON: no decision */
    }
  }
  return null;
}
