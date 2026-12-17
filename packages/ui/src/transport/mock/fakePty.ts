import type { Run, TerminalChannel, TerminalSize } from '@captain/protocol';

const enc = new TextEncoder();
const ESC = '\u001b[';
const dim = (s: string) => `${ESC}2m${s}${ESC}22m`;
const bold = (s: string) => `${ESC}1m${s}${ESC}22m`;
const green = (s: string) => `${ESC}32m${s}${ESC}39m`;
const yellow = (s: string) => `${ESC}33m${s}${ESC}39m`;
const blue = (s: string) => `${ESC}34m${s}${ESC}39m`;

/**
 * What a headless run (`claude -p --output-format stream-json`) leaves in its log: one event per
 * line, hook chatter included, as the daemon writes stdout (\n becomes \r\n).
 */
export function headlessScript(run: Pick<Run, 'model' | 'cwd'>): string[] {
  const events: unknown[] = [
    { type: 'system', subtype: 'hook_started', hook_name: 'SessionStart' },
    { type: 'system', subtype: 'init', model: run.model, cwd: run.cwd, tools: ['Bash', 'Read'] },
    {
      type: 'assistant',
      message: { content: [{ type: 'text', text: 'Reading the split and the code it touches.' }] },
    },
    {
      type: 'assistant',
      message: {
        content: [
          {
            type: 'tool_use',
            id: 'tu_1',
            name: 'Bash',
            input: { command: 'capi plan show --json' },
          },
        ],
      },
    },
    {
      type: 'user',
      message: {
        content: [{ type: 'tool_result', tool_use_id: 'tu_1', content: '{"ok":true,"data":{}}' }],
      },
    },
    {
      type: 'assistant',
      message: {
        content: [
          {
            type: 'tool_use',
            id: 'tu_2',
            name: 'Bash',
            input: { command: 'capi plan finding --kind missing_dep "Tree in the panel"' },
          },
        ],
      },
    },
    {
      type: 'user',
      message: {
        content: [
          { type: 'tool_result', tool_use_id: 'tu_2', content: 'unknown flag', is_error: true },
        ],
      },
    },
    {
      type: 'assistant',
      message: {
        content: [{ type: 'text', text: 'One finding: the tree needs the shell first.' }],
      },
    },
    {
      type: 'result',
      subtype: 'success',
      is_error: false,
      duration_ms: 41_200,
      num_turns: 5,
      total_cost_usd: 0.034,
    },
  ];
  return events.map((e) => `${JSON.stringify(e)}\r\n`);
}

/** What a Claude Code session looks like in its terminal, roughly. Enough to exercise xterm. */
export function bootScript(run: Pick<Run, 'model' | 'effort' | 'cwd'>): string[] {
  return [
    `${dim('$')} claude --model ${run.model}${run.effort === null ? '' : ` --effort ${run.effort}`}\r\n`,
    `${bold('✻ Claude Code')}  ${dim(run.cwd)}\r\n\r\n`,
    `${blue('●')} Reading the brief and acceptance criteria\r\n`,
    `${blue('●')} ${bold('Read')}(docs/TECH_DESIGN.md)\r\n  ${dim('⎿  Read 2441 lines')}\r\n`,
    `${blue('●')} ${bold('Bash')}(pnpm vitest run packages/adapters)\r\n`,
    `  ${dim('⎿')}  ${green('✓')} spawn ${dim('............')} PASS\r\n`,
    `     ${green('✓')} send ${dim('.............')} PASS\r\n`,
    `     ${yellow('○')} cost ${dim('.............')} SKIP (awaiting answer)\r\n`,
    `${blue('●')} Two tests pass, cost is waiting on a decision.\r\n\r\n`,
    `${dim('╭──────────────────────────────────────────────╮')}\r\n${dim('│')} > ${dim('                                           │')}\r\n${dim('╰──────────────────────────────────────────────╯')}\r\n`,
  ];
}

type Listener<T> = (value: T) => void;

/**
 * A fake pty with a scrollback log. `attach` behaves like the daemon's terminal connection: the
 * whole log so far arrives as a snapshot, then live output. Input is echoed only while the run is
 * taken over, matching the daemon rule that keystrokes need a take over (§6.2).
 */
export class FakePty {
  private log = '';
  private readonly outputs = new Set<Listener<Uint8Array>>();
  private readonly endeds = new Set<Listener<{ state: string; exitCode: number | null }>>();
  private line = '';
  private timers: ReturnType<typeof setTimeout>[] = [];
  ended = false;

  private readonly isTakenOver: () => boolean;

  constructor(isTakenOver: () => boolean) {
    this.isTakenOver = isTakenOver;
  }

  /** Everything written so far, as the daemon's output.log would hold it. */
  logText(): string {
    return this.log;
  }

  emit(text: string): void {
    this.log += text;
    const bytes = enc.encode(text);
    for (const l of this.outputs) l(bytes);
  }

  /** Emit lines one by one, `stepMs` apart. */
  play(lines: readonly string[], stepMs: number, onDone?: () => void): void {
    lines.forEach((text, i) => {
      this.timers.push(
        setTimeout(() => {
          this.emit(text);
        }, stepMs * i),
      );
    });
    if (onDone !== undefined) this.timers.push(setTimeout(onDone, stepMs * lines.length));
  }

  /** A message from "Message agent": shown as the agent receiving and answering it. */
  deliver(text: string, stepMs: number): void {
    this.play(
      [
        `${dim('>')} ${text}\r\n`,
        `${blue('●')} Understood. Continuing with that in mind.\r\n\r\n`,
        `${dim('│')} > \r\n`,
      ],
      stepMs,
    );
  }

  end(state: string, exitCode: number | null): void {
    if (this.ended) return;
    this.ended = true;
    for (const t of this.timers) clearTimeout(t);
    this.timers = [];
    this.emit(`\r\n${dim(`[run ${state}${exitCode === null ? '' : `, exit ${exitCode}`}]`)}\r\n`);
    for (const l of this.endeds) l({ state, exitCode });
  }

  attach(_size: TerminalSize, delayMs: number): TerminalChannel {
    const snapshotListeners = new Set<Listener<Uint8Array>>();
    const lagged = new Set<() => void>();
    const myOutputs = new Set<Listener<Uint8Array>>();
    const forward: Listener<Uint8Array> = (b) => {
      for (const l of myOutputs) l(b);
    };
    const myEnded = new Set<Listener<{ state: string; exitCode: number | null }>>();
    const forwardEnded: Listener<{ state: string; exitCode: number | null }> = (i) => {
      for (const l of myEnded) l(i);
    };
    let closed = false;
    // Snapshot first, then live bytes: same ordering promise as the daemon.
    setTimeout(() => {
      if (closed) return;
      const snap = enc.encode(this.log);
      for (const l of snapshotListeners) l(snap);
      this.outputs.add(forward);
      this.endeds.add(forwardEnded);
    }, delayMs);

    const on =
      <T>(set: Set<T>) =>
      (l: T) => {
        set.add(l);
        return () => set.delete(l);
      };

    return {
      onSnapshot: on(snapshotListeners),
      onOutput: on(myOutputs),
      onLagged: on(lagged),
      onEnded: on(myEnded),
      write: (data) => {
        if (closed || this.ended || !this.isTakenOver()) return;
        const text = typeof data === 'string' ? data : new TextDecoder().decode(data);
        this.typed(text);
      },
      resize: () => undefined,
      close: () => {
        closed = true;
        this.outputs.delete(forward);
        this.endeds.delete(forwardEnded);
      },
    };
  }

  private typed(text: string): void {
    for (const ch of text) {
      if (ch === '\r') {
        const line = this.line;
        this.line = '';
        this.emit(`\r\n${blue('●')} (you typed) ${line}\r\n${dim('│')} > `);
      } else if (ch === '\u007f') {
        if (this.line.length > 0) {
          this.line = this.line.slice(0, -1);
          this.emit('\b \b');
        }
      } else if (ch >= ' ') {
        this.line += ch;
        this.emit(ch);
      }
    }
  }
}
