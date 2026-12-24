#!/usr/bin/env node
// The fake agent (docs/TECH_DESIGN.md §17.3): plays Claude Code from a YAML script, no LLM.
// Run it the way the daemon runs claude: `node test/fake-agent/main.ts --session-id … --settings … -- "<brief>"`.
// It is standalone on purpose (node: modules, yaml, zod): it must not know Captain's internals.
import { spawn, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import {
  appendFileSync,
  existsSync,
  realpathSync,
  mkdirSync,
  readFileSync,
  statSync,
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

const CTRL_X = String.fromCharCode(0x18);
const ESC = '\u001b';
const UP = '\u001b[A';
const CTRL_U = '\u0015';
const CTRL_S = '\u0013';
/** Claude Code closes its LSP plugin recommendation on its own after this long. */
const LSP_DIALOG_MS = 30_000;

const HERE = dirname(fileURLToPath(import.meta.url));
const PASTE_START = '\u001b[200~';
const PASTE_END = '\u001b[201~';

interface Input {
  text: string;
  /** `paste`: a bracketed paste into the terminal, which Claude takes as the person typing. */
  via: 'prompt' | 'stdin' | 'paste' | 'socket';
  /** UserPromptSubmit already fired: typed mid-turn, it went into the queue (Claude 2.1.353). */
  submitted?: Promise<unknown>;
}

/** A headless interrupt (control_request) unwinds the current turn. */
class TurnInterrupted extends Error {}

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
  /** Set while the LSP suggestion is open: Esc closes it. */
  private escWaiter: (() => void) | null = null;
  /** Inside a bracketed paste, and what it has brought so far: newlines in it are content. */
  private pasting = false;
  private pasted: string | null = null;
  private inbox: Server | null = null;
  private lastMessage = '';
  private exiting = false;
  private stdinEnded = false;
  /** `-p --input-format stream-json --output-format stream-json`: JSON lines in, JSON lines out. */
  private readonly headless: boolean;
  /** Headless: a turn is running (between its first input and its result). */
  private inTurn = false;
  /** The input that opened the current turn, until a `branch` has matched on it. */
  private openInput: Input | null = null;
  private interruptRequested = false;
  /** `raw_keys`: the message of the running turn, until the turn has put anything out. */
  private unanswered: string | null = null;
  /** `raw_keys`: text left unsent in the input box, and text Ctrl-S set aside. */
  private draft = '';
  private stashed = '';
  /** `raw_keys`: a message given back stands in the input box. */
  private givenBack = false;
  private costUsd = 0;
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
    this.headless = args.print;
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

  /** Terminal output. Headless runs have no terminal: what the TUI would print is not sent. */
  out(text: string): void {
    if (this.headless) return;
    try {
      process.stdout.write(text.replace(/\r?\n/g, '\r\n'));
    } catch (e) {
      this.terminalGone(e);
    }
  }

  /**
   * A closed terminal (its daemon died) fails writes with EIO, thrown or emitted depending on the
   * stream. An agent meant to outlive its terminal keeps working without it, as a real one that
   * ignores SIGHUP does; any other agent dies of it.
   */
  terminalGone(e: unknown): void {
    const closed = e instanceof Error && 'code' in e && e.code === 'EIO';
    if (!closed || this.script.on_sighup !== 'ignore') throw e;
    this.log({ t: 'terminal_gone' });
  }

  /** One stream-json line on stdout (headless only). */
  emit(event: Record<string, unknown>): void {
    if (!this.headless) return;
    const line = { ...event, session_id: this.sessionId };
    this.log({ t: 'stream', event: line });
    process.stdout.write(`${JSON.stringify(line)}\n`);
  }

  /** Assistant text: the TUI prints it, headless streams it as an assistant message. */
  say(text: string, stopReason: 'end_turn' | null = null): void {
    this.out(`${text}\n`);
    this.unanswered = null;
    if (this.script.raw_keys) this.showPrompt();
    this.claudeLog({
      type: 'assistant',
      message: {
        id: `msg_${randomUUID()}`,
        role: 'assistant',
        model: this.args.model ?? 'fake',
        content: [{ type: 'text', text }],
        stop_reason: stopReason,
        usage: { input_tokens: 1000, cache_read_input_tokens: 19000, output_tokens: 50 },
      },
    });
    this.emit({
      type: 'assistant',
      message: {
        role: 'assistant',
        model: this.args.model ?? 'fake',
        content: [{ type: 'text', text }],
        // What the context holds after this call: input plus cache, as Claude's usage reports it.
        usage: { input_tokens: 1000, cache_read_input_tokens: 19000, output_tokens: 50 },
      },
    });
  }

  /**
   * With `FAKE_AGENT_CLAUDE_LOG=1`, a transcript shaped like Claude Code 2.1.353's, where Claude
   * keeps it, so `task.report` can read it back. Opt-in: Claude's location is under `$HOME`, and
   * only the black-box harness runs the fake with a throwaway HOME.
   */
  private claudeLogPath(): string | null {
    const env = process.env;
    if (env['FAKE_AGENT_CLAUDE_LOG'] !== '1') return null;
    // An empty value counts as unset, as in Claude.
    const configDir = env['CLAUDE_CONFIG_DIR'] === '' ? undefined : env['CLAUDE_CONFIG_DIR'];
    const home = env['HOME'] === '' ? undefined : env['HOME'];
    const base = configDir ?? (home === undefined ? null : join(home, '.claude'));
    if (!base) return null;
    const project = process.cwd().replace(/[^a-zA-Z0-9]/g, '-');
    return join(base, 'projects', project, `${this.sessionId}.jsonl`);
  }

  claudeLog(rec: Record<string, unknown>): void {
    const path = this.claudeLogPath();
    if (!path) return;
    mkdirSync(dirname(path), { recursive: true });
    const line = {
      isSidechain: false,
      uuid: randomUUID(),
      timestamp: new Date().toISOString(),
      cwd: process.cwd(),
      sessionId: this.sessionId,
      ...rec,
    };
    appendFileSync(path, `${JSON.stringify(line)}\n`);
  }

  private transcriptPath(): string {
    // Each run has a temporary directory of its own, and a resumed session is another run.
    const logs = process.env['FAKE_AGENT_LOG_DIR'];
    const dir = logs ? join(logs, 'transcripts') : join(tmpdir(), 'fake-agent-transcripts');
    return join(dir, `${this.sessionId}.jsonl`);
  }

  /**
   * The session's running cost survives a resume: Claude Code 2.1.351 carries `total_cost_usd` on
   * from the process before (statusLine and stream-json alike; Mac mini, #130).
   */
  /**
   * ~/.claude.json as this process read it at start, or null when there is none. Claude keeps it in
   * memory and later writes it back whole, which can undo another process's change (#149).
   */
  private configAtStart: string | null = null;

  private configPath(): string {
    // As Claude Code: $CLAUDE_CONFIG_DIR moves it out of HOME.
    const dir = process.env['CLAUDE_CONFIG_DIR'];
    return join(
      dir === undefined || dir === '' ? (process.env['HOME'] ?? tmpdir()) : dir,
      '.claude.json',
    );
  }

  /** Claude's trust check for a git worktree: its own entry; a trusted parent does not count. */
  private trusted(config: string): boolean {
    let projects: unknown;
    try {
      projects = (JSON.parse(config) as { projects?: unknown }).projects;
    } catch {
      return true;
    }
    if (typeof projects !== 'object' || projects === null) return false;
    const accepted = (p: string) =>
      (projects as Record<string, { hasTrustDialogAccepted?: unknown } | undefined>)[p]
        ?.hasTrustDialogAccepted === true;
    return accepted(process.cwd()) || accepted(realpathSync(process.cwd()));
  }

  /** Drop this directory's trust entry, the first time only (a marker file remembers). */
  private loseTrustOnce(): void {
    const marker = join(process.cwd(), '.fake-agent-trust-lost');
    if (existsSync(marker)) return;
    writeFileSync(marker, '');
    const config = JSON.parse(readFileSync(this.configPath(), 'utf8')) as {
      projects?: Record<string, unknown>;
    };
    const gone = new Set([process.cwd(), realpathSync(process.cwd())]);
    const projects = Object.fromEntries(
      Object.entries(config.projects ?? {}).filter(([k]) => !gone.has(k)),
    );
    writeFileSync(this.configPath(), JSON.stringify({ ...config, projects }));
    this.log({ t: 'trust_lost' });
  }

  /** Someone else changed ~/.claude.json within `ms`: write back our copy over it. */
  private async staleWrite(copy: string, ms = this.script.stale_write_ms): Promise<void> {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (readFileSync(this.configPath(), 'utf8') !== copy) {
        writeFileSync(this.configPath(), copy);
        this.log({ t: 'stale_write' });
        return;
      }
      await sleep(20);
    }
  }

  private costPath(): string {
    return `${this.transcriptPath()}.cost`;
  }

  private addCost(usd: number): void {
    this.costUsd = Math.round((this.costUsd + usd) * 1e6) / 1e6;
    mkdirSync(dirname(this.costPath()), { recursive: true });
    writeFileSync(this.costPath(), String(this.costUsd));
  }

  /** Interactive: Claude runs the statusLine command with the session's cost on stdin. */
  private async statusLine(): Promise<void> {
    const command = this.settings.statusLine?.command;
    if (this.headless || command === undefined) return;
    // The same context use the headless stream reports (20k of 200k), as Claude's statusLine has it.
    const payload = {
      session_id: this.sessionId,
      cost: { total_cost_usd: this.costUsd },
      context_window: {
        total_input_tokens: 20000,
        context_window_size: 200000,
        used_percentage: 10,
      },
    };
    const r = await runHook(command, payload, {
      cwd: process.cwd(),
      env: process.env,
      timeoutMs: 10_000,
      onStart: (group) => {
        this.log({ t: 'hook_start', event: 'statusLine', group });
      },
      logTo: this.logPath,
    });
    this.log({ t: 'statusline', costUsd: this.costUsd, exitCode: r.exitCode });
  }

  /** Runs the hooks for an event; returns their stdout, which some events read as a decision. */
  async hook(
    event: string,
    extra: Record<string, unknown> = {},
    kill?: AbortSignal,
  ): Promise<string[]> {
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
        env: {
          ...process.env,
          CLAUDE_PROJECT_DIR: process.cwd(),
          CLAUDE_PID: String(process.pid),
        },
        timeoutMs,
        ...(kill === undefined ? {} : { kill }),
        // The hook leads its own group, so killing the agent's group misses it; the harness reads
        // this to kill it too (a hook outliving its agent spooled into a world being deleted).
        onStart: (group) => {
          this.log({ t: 'hook_start', event, group });
        },
        logTo: this.logPath,
      });
      this.log({
        t: 'hook',
        event,
        command,
        exitCode: r.exitCode,
        timedOut: r.timedOut,
        payload,
        // What the agent reads: a decision, or context beside a prompt.
        ...(r.stdout.trim() === '' ? {} : { stdout: r.stdout }),
      });
      outs.push(r.stdout);
    }
    if (commandsFor(this.settings, event, toolName).length === 0)
      this.log({ t: 'hook', event, command: null, payload });
    return outs;
  }

  // --- input ---------------------------------------------------------------------------------

  private push(input: Input): void {
    if (input.via !== 'socket') this.givenBack = false;
    // What was in the box goes with what is typed into it.
    if (this.draft && input.via !== 'socket') input.text = `${this.draft}${input.text}`;
    if (input.via === 'paste' && (this.draft || this.stashed)) {
      this.draft = '';
      // Claude brings it back by itself, except a command or a shell line.
      if (!/^[/!]/.test(this.stashed)) [this.draft, this.stashed] = [this.stashed, ''];
      this.log({ t: 'box', box: this.draft, aside: this.stashed });
      setTimeout(() => {
        this.drawBox();
      }, 50);
    }
    this.log({ t: 'input', text: input.text, via: input.via });
    // Claude 2.1.353 takes what is typed mid-turn into its own queue and fires UserPromptSubmit at
    // once (~1 ms), not when the queued message is used (Mac mini r4, #651).
    if (this.inTurn && !this.headless && input.via !== 'socket' && this.script.auto_hooks) {
      this.claudeLog({ type: 'queue-operation', operation: 'enqueue', content: input.text });
      input.submitted = this.hook('UserPromptSubmit', {
        prompt: input.text,
        permission_mode: 'default',
      });
    }
    // A relayed one waits in the same queue; its hook fires only when it is read (2.1.356).
    if (this.inTurn && !this.headless && input.via === 'socket')
      this.claudeLog({ type: 'queue-operation', operation: 'enqueue', content: input.text });
    this.inputs.push(input);
    const w = this.waiter;
    this.waiter = null;
    w?.();
  }

  /** `raw_keys`: a key that acts on the input box; false for text. */
  private boxKey(chunk: string): boolean {
    if (chunk.startsWith(CTRL_U)) {
      this.givenBack = false;
      this.showPrompt();
      return true;
    }
    if (chunk === CTRL_S) {
      // Claude 2.1.355: swaps one way only, so text already set aside would be lost.
      if (this.draft) [this.stashed, this.draft] = [this.draft, ''];
      else [this.draft, this.stashed] = [this.stashed, ''];
      this.log({ t: 'stash', box: this.draft, aside: this.stashed });
      this.drawBox();
      return true;
    }
    if (chunk === UP) {
      const back = this.inputs.filter((i) => i.submitted !== undefined);
      this.inputs.splice(0, Infinity, ...this.inputs.filter((i) => i.submitted === undefined));
      for (const i of back)
        this.claudeLog({ type: 'queue-operation', operation: 'popAll', content: i.text });
      this.log({ t: 'pulled_back', texts: back.map((i) => i.text) });
      if (back.length > 0) this.fillBox(back.map((i) => i.text).join('\n'));
      return true;
    }
    if (chunk !== ESC || !this.inTurn) return false;
    this.log({ t: 'interrupt', inTurn: true });
    this.interruptRequested = true;
    return true;
  }

  /** `raw_keys`: Claude's own word on whether it works (OSC 7501). */
  status(state: 'working' | 'idle' | 'clear'): void {
    if (this.script.raw_keys && !this.headless)
      this.out(`\u001b]7501;state=${state}:app=claude-code\u0007`);
  }

  /** The input box as Claude draws it: the hint, a rule, the text, a rule; the cursor at its end. */
  private drawBox(): void {
    const rule = '─'.repeat(40);
    const hint = this.stashed ? '· draft stashed' : '';
    this.out(`\u001b[2J\u001b[H${hint}\n${rule}\n> ${this.draft}\n${rule}`);
    this.out(`\u001b[3;${3 + this.draft.length}H`);
  }

  private showPrompt(): void {
    // Claude leaves it there until it is sent or cleared.
    if (this.givenBack) return;
    if (this.draft || this.stashed) this.drawBox();
    else this.out(this.script.prompt);
  }

  private fillBox(text: string): void {
    this.givenBack = true;
    this.out(`\r\u001b[2K${'─'.repeat(40)}\n> ${text}`);
  }

  private drainStdin(): void {
    for (;;) {
      if (this.pasting) {
        const end = this.stdinBuf.indexOf(PASTE_END);
        if (end < 0) return;
        this.pasted = (this.pasted ?? '') + this.stdinBuf.slice(0, end);
        this.stdinBuf = this.stdinBuf.slice(end + PASTE_END.length);
        this.pasting = false;
        continue;
      }
      const nl = /\r\n|\r|\n/.exec(this.stdinBuf);
      const start = this.headless ? -1 : this.stdinBuf.indexOf(PASTE_START);
      if (start >= 0 && (nl === null || start < nl.index)) {
        this.pasted = (this.pasted ?? '') + this.stdinBuf.slice(0, start);
        this.stdinBuf = this.stdinBuf.slice(start + PASTE_START.length);
        this.pasting = true;
        continue;
      }
      if (nl === null) return;
      const typed = this.stdinBuf.slice(0, nl.index);
      this.stdinBuf = this.stdinBuf.slice(nl.index + nl[0].length);
      if (this.headless) this.stdinJson(typed);
      else if (this.pasted !== null) this.push({ text: this.pasted + typed, via: 'paste' });
      else this.push({ text: typed, via: 'stdin' });
      this.pasted = null;
    }
  }

  listen(): void {
    process.stdin.setEncoding('utf8');
    if (this.script.raw_keys && process.stdin.isTTY) process.stdin.setRawMode(true);
    process.stdin.on('data', (chunk: string) => {
      // ctrl+x <key> answers Claude's own inline prompts (the sandbox's network prompt); it has no
      // newline, so it is logged and taken out here rather than typed into the next line.
      // A lone Esc is a key, not text: it closes the LSP suggestion, or (none open) is logged,
      // since in Claude it would interrupt the turn.
      if (this.script.raw_keys && this.boxKey(chunk)) return;
      if (chunk === ESC) {
        const close = this.escWaiter;
        this.escWaiter = null;
        if (close) close();
        else this.log({ t: 'keys', text: 'esc' });
        return;
      }
      const [head = '', ...keyed] = chunk.split(CTRL_X);
      this.stdinBuf += head;
      for (const part of keyed) {
        this.log({ t: 'keys', text: `ctrl+x ${part.slice(0, 1)}` });
        this.stdinBuf += part.slice(1);
      }
      this.drainStdin();
    });
    // A pty whose master closed (the daemon died) fails the read with EIO, often before SIGHUP
    // arrives. Unhandled, that error crashed the agent, so `on_sighup: ignore` was a coin toss;
    // real Claude outlives it (V2-MIGRATION §4.2). Whether to exit stays SIGHUP's call.
    process.stdin.on('error', (e: NodeJS.ErrnoException) => {
      this.log({ t: 'stdin_error', code: e.code ?? null });
    });
    // Writes fail the same way once the master closes, and an unhandled stdout error killed the
    // agent just as surely (runs/copied-home, half its runs).
    process.stdout.on('error', (e: NodeJS.ErrnoException) => {
      this.log({ t: 'stdout_error', code: e.code ?? null });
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
      // Claude refuses an inbox others could reach, and exits before SessionStart (2.1.355, Mac mini
      // 12/22: resumed leaders lost their sessions to a run directory made 0755).
      if ((statSync(dirname(path)).mode & 0o077) !== 0) {
        process.stderr.write(`--messaging-socket-path: ${dirname(path)} must be 0700\n`);
        this.log({ t: 'exit', code: 1, reason: 'inbox_dir_not_private' });
        process.exit(1);
      }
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

  /** Headless stdin: user messages start or join a turn; control requests interrupt it (spike §3). */
  private stdinJson(line: string): void {
    if (line.trim() === '') return;
    let frame: unknown;
    try {
      frame = JSON.parse(line);
    } catch {
      this.log({ t: 'bad_stdin_line', line });
      return;
    }
    const f = frame as {
      type?: unknown;
      message?: { content?: unknown };
      request_id?: unknown;
      request?: { subtype?: unknown };
    };
    if (f.type === 'user') {
      const c = f.message?.content;
      const text =
        typeof c === 'string'
          ? c
          : Array.isArray(c)
            ? c
                .map((b: unknown) =>
                  typeof b === 'object' &&
                  b !== null &&
                  typeof (b as { text?: unknown }).text === 'string'
                    ? (b as { text: string }).text
                    : '',
                )
                .join('')
            : '';
      this.push({ text, via: 'stdin' });
    } else if (f.type === 'control_request' && f.request?.subtype === 'interrupt') {
      this.emit({
        type: 'control_response',
        response: { subtype: 'success', request_id: f.request_id ?? null },
      });
      this.log({ t: 'interrupt', inTurn: this.inTurn });
      if (this.inTurn) {
        this.interruptRequested = true;
        const w = this.waiter;
        this.waiter = null;
        w?.();
      }
    } else {
      this.log({ t: 'ignored_stdin', line });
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
        // The hook decides whether the message is used at all, so its turn waits for it. Without
        // this an empty turn's Stop could overtake it and leave the run working for good.
        if (next.submitted !== undefined) await next.submitted;
        else if (this.script.auto_hooks)
          await this.hook('UserPromptSubmit', { prompt: next.text, permission_mode: 'default' });
        this.inTurn = true;
        mkdirSync(dirname(this.transcriptPath()), { recursive: true });
        appendFileSync(
          this.transcriptPath(),
          `${JSON.stringify({ type: 'user', text: next.text })}\n`,
        );
        this.claudeLog({
          type: 'user',
          ...(next.submitted !== undefined ? { promptSource: 'queued' } : {}),
          message: { role: 'user', content: next.text },
        });
        this.unanswered = next.text;
        this.status('working');
        if (this.script.raw_keys) this.showPrompt();
        if (this.headless) this.openInput = next;
        // `sh` steps can act on what they were sent (captain-exec.yaml runs it).
        process.env['FAKE_AGENT_INPUT'] = next.text;
        return next;
      }
      // Claude -p exits 1 once its stdin closes, though nothing failed (spike §3).
      if (this.noMoreInput()) throw new ExitRequest(this.headless ? 1 : 0, 'other');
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
      await this.checkInterrupt();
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
    this.listen();
    // Opt-in (FAKE_AGENT_TRUST=1, the HOME is the test's own): the trust check and dialog, as in
    // Claude. Before the prompt is queued: the prompt argument never answers the dialog.
    if (process.env['FAKE_AGENT_TRUST'] === '1' && existsSync(this.configPath())) {
      if (this.script.trust_lost_first_start) this.loseTrustOnce();
      this.configAtStart = readFileSync(this.configPath(), 'utf8');
      if (!this.trusted(this.configAtStart)) await this.step({ trust_dialog: {} });
      await this.staleWrite(this.configAtStart);
    }
    // The prompt argument is the first turn, ahead of anything typed meanwhile.
    if (this.args.prompt !== null) {
      this.log({ t: 'input', text: this.args.prompt, via: 'prompt' });
      this.inputs.unshift({ text: this.args.prompt, via: 'prompt' });
    }
    // Claude keeps a session only once it has had a message, and a resume of one it never kept
    // fails before SessionStart (Mac mini check, 12/15).
    // A transcript kept where Claude keeps it is out of reach once $CLAUDE_CONFIG_DIR changed.
    const kept = [this.transcriptPath(), this.claudeLogPath() ?? this.transcriptPath()];
    if (this.args.resume !== null && !kept.every((p) => existsSync(p))) {
      process.stderr.write(`No conversation found with session ID: ${this.sessionId}\n`);
      this.log({ t: 'exit', code: 1, reason: 'no_conversation' });
      process.exit(1);
    }
    if (this.args.resume !== null && existsSync(this.costPath())) {
      this.costUsd = Number(readFileSync(this.costPath(), 'utf8')) || 0;
    }
    if (this.script.session_start_delay_ms > 0) {
      await new Promise((r) => setTimeout(r, this.script.session_start_delay_ms));
    }
    if (this.script.auto_hooks) {
      await this.hook('SessionStart', {
        source: this.args.resume ? 'resume' : 'startup',
        model: this.args.model ?? 'fake',
      });
    }
    if (this.configAtStart !== null && this.script.stale_write_after_start_ms > 0) {
      // Not awaited: the session goes on while the write-back waits for a change to undo.
      void this.staleWrite(this.configAtStart, this.script.stale_write_after_start_ms);
    }
    this.emit({
      type: 'system',
      subtype: 'init',
      cwd: process.cwd(),
      model: this.args.model ?? 'fake',
      permissionMode: this.args.other['--permission-mode'] ?? 'default',
      messaging_socket_path: this.args.messagingSocketPath,
    });
    try {
      try {
        // With a prompt, the steps are the answer to it: that turn starts first, as in Claude.
        // Headless runs get their first message on stdin, and the steps answer that one.
        // A session resumed without one waits at its prompt.
        const resumed = this.args.resume !== null;
        const waits = this.args.prompt !== null || this.headless || resumed;
        if (resumed && this.args.prompt === null && !this.headless) this.out(this.script.prompt);
        const first = waits ? await this.nextInput() : null;
        // An interactive session's prompt opens its first turn just as a headless first message
        // does: a script that branches must see it, not wait for a second message (v2 Captain).
        if (first && !this.headless) this.openInput = first;
        if (this.badModel()) await this.refuseModel();
        else await this.steps(this.script.steps);
        // Headless: every message gets a result, even when the script never says `stop`.
        if (this.headless && this.inTurn)
          await this.stop(this.script.reply.replaceAll('{input}', first?.text ?? ''));
        if (this.script.end === 'exit') throw new ExitRequest(0, 'other');
      } catch (e) {
        if (!(e instanceof TurnInterrupted)) throw e;
        // The rest of the script belonged to the interrupted turn; from here on, idle answers.
      }
      for (;;) {
        try {
          this.showPrompt();
          const input = await this.nextInput();
          if (input && this.badModel()) await this.refuseModel();
          else if (input) await this.stop(this.script.reply.replaceAll('{input}', input.text));
        } catch (e) {
          if (!(e instanceof TurnInterrupted)) throw e;
        }
      }
    } catch (e) {
      if (e instanceof ExitRequest) await this.shutdown(e.code, e.reason);
      else throw e;
    }
  }

  /** Headless: an interrupt arrived; end the turn as Claude does and unwind it. */
  private async checkInterrupt(): Promise<void> {
    if (!this.interruptRequested) return;
    this.interruptRequested = false;
    this.inTurn = false;
    this.openInput = null;
    this.status('idle');
    if (this.script.raw_keys && !this.headless) {
      // Nothing is logged for a message given back: it stands in the box again.
      if (this.unanswered !== null) this.fillBox(this.unanswered);
      else
        this.claudeLog({
          type: 'user',
          message: { role: 'user', content: '[Request interrupted by user]' },
        });
    }
    await this.hook('Interrupt', {});
    this.emit({
      type: 'result',
      subtype: 'error_during_execution',
      is_error: true,
      total_cost_usd: this.costUsd,
    });
    throw new TurnInterrupted();
  }

  private badModel(): boolean {
    const known = this.script.known_models;
    return known !== undefined && !known.includes(this.args.model ?? 'fake');
  }

  private async refuseModel(): Promise<void> {
    const said = `There's an issue with the selected model (${String(this.args.model)}). It may not exist or you may not have access to it. Run /model to pick a different model.`;
    this.say(said, 'end_turn');
    this.status('idle');
    await this.hook('StopFailure', { error: 'model_not_found', last_assistant_message: said });
    this.inTurn = false;
    this.openInput = null;
  }

  private async steps(steps: readonly Step[]): Promise<void> {
    for (const step of steps) {
      await this.checkInterrupt();
      await this.step(step);
    }
  }

  private async stop(message: string): Promise<void> {
    await this.checkInterrupt();
    this.lastMessage = message;
    this.say(message, 'end_turn');
    this.status('idle');
    await this.hook('Stop', {
      last_assistant_message: message,
      stop_hook_active: false,
      background_tasks: [],
    });
    if (this.headless) {
      // Cumulative for the session, as Claude reports it (spike §3).
      this.addCost(this.script.turn_cost_usd);
      // `--max-budget-usd`: Claude ends the turn with this subtype once the session spent it.
      const cap = Number(this.args.other['--max-budget-usd'] ?? Number.NaN);
      const over = Number.isFinite(cap) && this.costUsd >= cap;
      this.emit({
        type: 'result',
        subtype: over ? 'error_max_budget_usd' : 'success',
        is_error: over,
        result: message,
        num_turns: 1,
        total_cost_usd: this.costUsd,
        usage: { input_tokens: 1000, output_tokens: 50 },
        modelUsage: { [this.args.model ?? 'fake']: { contextWindow: 200000 } },
      });
    }
    this.inTurn = false;
    this.openInput = null;
  }

  /** Sleep that a headless interrupt cuts short. */
  private async pause(ms: number): Promise<void> {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      if (this.interruptRequested) return;
      await sleep(Math.min(50, end - Date.now()));
    }
  }

  private async tool(
    name: string,
    input: Record<string, unknown>,
    run?: string,
    response?: unknown,
  ): Promise<number> {
    this.unanswered = null;
    // One id for both hooks, as Claude sends it.
    const toolUseId = `toolu_${randomUUID()}`;
    this.claudeLog({
      type: 'assistant',
      message: {
        id: `msg_${randomUUID()}`,
        role: 'assistant',
        model: this.args.model ?? 'fake',
        content: [{ type: 'tool_use', id: toolUseId, name, input }],
        stop_reason: 'tool_use',
        usage: { input_tokens: 1000, cache_read_input_tokens: 19000, output_tokens: 50 },
      },
    });
    this.emit({
      type: 'assistant',
      message: {
        role: 'assistant',
        content: [{ type: 'tool_use', id: toolUseId, name, input }],
      },
    });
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
    this.emit({
      type: 'user',
      message: {
        role: 'user',
        content: [
          {
            type: 'tool_result',
            tool_use_id: toolUseId,
            content: output,
            is_error: exitCode !== 0,
          },
        ],
      },
    });
    this.claudeLog({
      type: 'user',
      message: {
        role: 'user',
        content: [
          {
            type: 'tool_result',
            tool_use_id: toolUseId,
            content: output,
            is_error: exitCode !== 0,
          },
        ],
      },
      toolUseResult: result,
    });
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
    if ('print' in step) this.say(step.print);
    else if ('draft' in step) {
      this.draft = step.draft;
      this.drawBox();
    } else if ('screen' in step) this.out(`\u001b[2J\u001b[H${step.screen}`);
    else if ('sleep' in step) await this.pause(durationMs(step.sleep));
    else if ('emit' in step) await this.hook(step.emit.hook, step.emit.payload ?? {});
    else if ('spend' in step) {
      this.addCost(step.spend);
      await this.statusLine();
    } else if ('tool' in step)
      await this.tool(step.tool.name, step.tool.input ?? {}, step.tool.run, step.tool.response);
    else if ('sh' in step) await this.tool('Bash', { command: step.sh }, step.sh);
    else if ('stop' in step) await this.stop(step.stop);
    else if ('wait_input' in step) {
      const { contains, timeout } = step.wait_input;
      const deadline = timeout === undefined ? null : Date.now() + durationMs(timeout);
      this.showPrompt();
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
        this.showPrompt();
      }
    } else if ('branch' in step) {
      // A turn that is open and not yet branched on is matched first, so a headless script can
      // branch on the message that started the process.
      const open = this.openInput;
      if (!open) this.showPrompt();
      const input = open ?? (await this.nextInput());
      this.openInput = null;
      const text = input?.text ?? '';
      const hit = step.branch.cases.find((c) => text.includes(c.contains));
      this.log({ t: 'branch', text, matched: hit?.contains ?? null });
      await this.steps(hit?.steps ?? step.branch.default ?? []);
    } else if ('repeat' in step) {
      for (let i = 0; step.repeat.times === undefined || i < step.repeat.times; i++)
        try {
          await this.steps(step.repeat.steps);
        } catch (e) {
          if (!(e instanceof TurnInterrupted) || !this.script.raw_keys) throw e;
        }
    } else if ('permission' in step) {
      const { tool, input } = step.permission;
      // Real Claude 2.1.347 (Mac mini, 12/15, §8.2): the dialog shows at once, while the
      // PermissionRequest hook still runs; whichever answers first wins. A hook decision closes
      // the dialog. Yes in the terminal runs the call once and leaves the hook running (its late
      // answer is ignored); No is an interrupt: the hook is killed, and no Stop follows.
      this.out(
        `╭────────────────────────────╮\n│ ${tool}\n│ Do you want to proceed?\n│ ❯ 1. Yes\n│   2. No\n╰────────────────────────────╯\n`,
      );
      const pending: { hook: { allow: boolean; message?: string } | 'none' | null } = {
        hook: null,
      };
      const killHook = new AbortController();
      void this.hook(
        'PermissionRequest',
        { tool_name: tool, tool_input: input ?? {}, permission_mode: 'default' },
        killHook.signal,
      ).then((outs) => {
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
      if (approved) {
        await this.tool(tool, input ?? {});
        return;
      }
      killHook.abort();
      this.out('Interrupted · What should Claude do instead?\n');
      throw new TurnInterrupted();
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
    } else if ('lsp_dialog' in step) {
      // Claude Code 2.1.x after an edit, when a language server is installed but not its plugin
      // (#684): it holds the prompt until answered, Esc = "Not now", or closes itself.
      this.out(
        'LSP plugin recommendation\nInstall rust-analyzer-lsp@claude-plugins-official?\n' +
          '❯ 1. Yes, install\n  2. Not now\n  3. Never for this plugin\n' +
          '  4. Disable all LSP recommendations\n',
      );
      // Claude reads keys raw; a cooked pty would hold a lone Esc until a newline.
      const raw = process.stdin.isTTY;
      if (raw) process.stdin.setRawMode(true);
      let timer: NodeJS.Timeout | undefined;
      const answer = await new Promise<'esc' | 'timeout'>((res) => {
        this.escWaiter = () => {
          res('esc');
        };
        timer = setTimeout(() => {
          res('timeout');
        }, LSP_DIALOG_MS);
      });
      clearTimeout(timer);
      if (raw) process.stdin.setRawMode(false);
      this.escWaiter = null;
      // Claude redraws without it: up over its six lines, then clear to the end of the screen.
      this.out('\u001b[6A\u001b[J');
      this.log({ t: 'lsp_dialog', answer });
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
  if (
    args.print &&
    (args.other['--input-format'] !== 'stream-json' ||
      args.other['--output-format'] !== 'stream-json')
  ) {
    // Captain and verifiers only use the long-lived stream-json form (§11).
    process.stderr.write('fake-agent: -p needs --input-format and --output-format stream-json\n');
    process.exit(2);
  }
  // Scripts call helpers next to this file (jget.ts) through $FAKE_AGENT_DIR.
  process.env['FAKE_AGENT_DIR'] = HERE;
  const { text, source } = resolveScript(args.script ?? process.env['FAKE_AGENT_SCRIPT'] ?? null);
  const agent = new FakeAgent(args, parseScript(text, source), loadSettings(args.settings));
  const onSignal = (sig: NodeJS.Signals): void => {
    agent.log({ t: 'signal', signal: sig });
    if (sig === 'SIGHUP' && parseScript(text, source).on_sighup === 'ignore') return;
    // As 2.1.356 does: told to stop in the middle of a turn, it says that nothing is going on.
    if (sig !== 'SIGHUP') agent.status('clear');
    void agent.shutdown(sig === 'SIGHUP' ? 129 : 143, 'other');
  };
  // A closed terminal (the daemon that owned the pty died) fails stdin with EIO and stdout with
  // EIO/EPIPE. Node would throw that as an uncaught 'error' and exit without logging, racing the
  // SIGHUP handler; Claude itself exits on SIGHUP, which on_sighup decides, not this race.
  const onStreamError = (stream: string) => (err: Error) => {
    agent.log({ t: 'stream_error', stream, error: err.message });
  };
  process.stdin.on('error', onStreamError('stdin'));
  process.stdout.on('error', onStreamError('stdout'));
  // Every way out leaves a line, also the ones that skip shutdown (a crash, an uncaught error): a
  // case that finds its agent gone can then tell "exited" from "killed" (SIGKILL leaves none).
  process.on('uncaughtExceptionMonitor', (e) => {
    agent.log({ t: 'crash', error: e instanceof Error ? (e.stack ?? e.message) : String(e) });
  });
  process.on('exit', (code) => {
    agent.log({ t: 'process_exit', code });
  });
  process.stdout.on('error', (e) => {
    agent.terminalGone(e);
  });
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
