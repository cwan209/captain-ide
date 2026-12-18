import headless from '@xterm/headless';
import { execFileSync, spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { REPO_ROOT, capiCommand, type World } from './harness.ts';

const { Terminal } = headless;
const RELAY = fileURLToPath(new URL('./pty-relay.py', import.meta.url));

/**
 * Unicode 9+ widths, as iTerm2 and Terminal.app draw: xterm's built-in Unicode 6 table makes most
 * emoji one cell, which is not what a person sees. Same rules as packages/tui/src/width.ts.
 */
const WIDE =
  /[\p{Emoji_Presentation}\u1100-\u115F\u2E80-\u303E\u3041-\u33FF\u3400-\u4DBF\u4E00-\u9FFF\uA000-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE6F\uFF00-\uFF60\uFFE0-\uFFE6]/u;
const ZERO = /[\p{Mn}\p{Me}\p{Cf}\uFE00-\uFE0F]/u;
function wcwidth(cp: number): 0 | 1 | 2 {
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return 0;
  if (cp < 0x300) return 1;
  const ch = String.fromCodePoint(cp);
  if (ZERO.test(ch)) return 0;
  return WIDE.test(ch) ? 2 : 1;
}
const MODERN_WIDTHS = {
  version: 'modern',
  wcwidth,
  charProperties(cp: number, preceding: number): number {
    let width: number = wcwidth(cp);
    let join = width === 0 && preceding !== 0;
    if (join) {
      const prev = (preceding >> 1) & 3;
      if (prev === 0) join = false;
      else width = cp === 0xfe0f ? 2 : prev;
    }
    return ((width & 3) << 1) | (join ? 1 : 0);
  },
};

/**
 * `capi <argv>` in a real pseudo-terminal, read back through a headless xterm: what a person would
 * see in iTerm2, as text. For the TUI and `capi run attach`, which refuse to run without a TTY.
 */
export interface PtyCapi {
  /** The visible screen, one line per row, trailing spaces trimmed. */
  screen(): string;
  write(data: string): void;
  /** Resolves when `text` is on screen (or `pred` holds); rejects with the screen after `ms`. */
  waitFor(text: string | ((screen: string) => boolean), ms?: number): Promise<string>;
  /** 0-based cell of the first occurrence of `text` on screen (wide characters take two cells). */
  at(text: string): { x: number; y: number };
  /** Everything the program wrote, escapes included: for bells and OSC sequences. */
  raw(): string;
  exited: Promise<number>;
  kill(): void;
  /** Pause / resume the program (not its pty relay): input typed meanwhile waits in the pty. */
  pause(stop: boolean): void;
}

export function ptyCapi(
  w: World,
  argv: readonly string[],
  size = { cols: 140, rows: 40 },
  env: Readonly<Record<string, string>> = {},
): PtyCapi {
  return ptyProcess(capiCommand()[0], [...capiCommand()[1], ...argv], {
    cwd: w.repo,
    env: {
      ...w.env,
      TERM: 'xterm-256color',
      CAPTAIN_TUI_ENTRY: `${REPO_ROOT}/packages/tui/dist/capi-tui.mjs`,
      ...env,
    },
    size,
  });
}

/** A program under a pty, with the headless xterm that reads it (the smoke test renders it). */
export interface PtyProcess extends PtyCapi {
  term: InstanceType<typeof Terminal>;
}

/** Any command in a real pseudo-terminal, read back through a headless xterm. */
export function ptyProcess(
  file: string,
  args: readonly string[],
  opts: { cwd: string; env: NodeJS.ProcessEnv; size: { cols: number; rows: number } },
): PtyProcess {
  const { size } = opts;
  const term = new Terminal({ cols: size.cols, rows: size.rows, allowProposedApi: true });
  term.unicode.register(MODERN_WIDTHS);
  term.unicode.activeVersion = MODERN_WIDTHS.version;
  // A Python stdlib relay makes the pty: node-pty is a native module only core and daemon may use.
  const p = spawn('python3', [RELAY, String(size.cols), String(size.rows), '--', file, ...args], {
    cwd: opts.cwd,
    env: opts.env,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  let raw = '';
  p.stdout.on('data', (d: Buffer) => {
    raw += d.toString('utf8');
    term.write(new Uint8Array(d));
  });
  const exited = new Promise<number>((resolve) => {
    p.on('exit', (code) => {
      resolve(code ?? 1);
    });
  });
  const screen = (): string => {
    const buf = term.buffer.active;
    const out: string[] = [];
    for (let y = 0; y < term.rows; y++)
      out.push((buf.getLine(buf.viewportY + y)?.translateToString(true) ?? '').trimEnd());
    return out.join('\n');
  };
  return {
    term,
    screen,
    write: (d) => {
      p.stdin.write(d);
    },
    async waitFor(want, ms = 15_000) {
      const ok = typeof want === 'string' ? (s: string) => s.includes(want) : want;
      const until = Date.now() + ms;
      for (;;) {
        // Let xterm finish parsing what arrived before reading the screen.
        await new Promise<void>((r) => {
          term.write('', r);
        });
        const s = screen();
        if (ok(s)) return s;
        if (Date.now() > until)
          throw new Error(`timed out waiting for ${String(want)}; screen:\n${s}`);
        await new Promise((r) => setTimeout(r, 100));
      }
    },
    at(text) {
      const buf = term.buffer.active;
      for (let y = 0; y < term.rows; y++) {
        const line = buf.getLine(buf.viewportY + y);
        if (!line) continue;
        let s = '';
        const xs: number[] = [];
        for (let x = 0; x < term.cols; x++) {
          const c = line.getCell(x);
          if (!c || c.getWidth() === 0) continue;
          const ch = c.getChars() || ' ';
          xs.push(...new Array<number>(ch.length).fill(x));
          s += ch;
        }
        const i = s.indexOf(text);
        if (i >= 0) return { x: xs[i] ?? 0, y };
      }
      throw new Error(`not on screen: ${text}\n${screen()}`);
    },
    raw: () => raw,
    exited,
    kill: () => {
      p.kill();
    },
    pause: (stop) => {
      execFileSync('pkill', [stop ? '-STOP' : '-CONT', '-P', String(p.pid)]);
    },
  };
}
