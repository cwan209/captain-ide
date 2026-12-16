import { CaptainError, METHODS } from '@captain/protocol';
import { type ClientOptions, connect, type Connection } from '../client.ts';
import { buildHash, credential, socketPath } from '../env.ts';
import { openTerminal, type TerminalClient, type TerminalClientOptions } from '../terminal.ts';
import type { LocalIo } from './io.ts';

export const ATTACH_USAGE = 'capi run attach <run>   (Ctrl+] detaches; the agent keeps running)';

/** Ctrl+]: telnet's escape, rarely bound by agents, and never sent to the pty. */
export const DETACH_BYTE = 0x1d;

/** The real terminal this command drives. Injected in tests. */
export interface Tty {
  isTTY: boolean;
  cols(): number;
  rows(): number;
  write(data: string | Uint8Array): void;
  setRaw(on: boolean): void;
  onData(fn: (chunk: Uint8Array) => void): () => void;
  onResize(fn: () => void): () => void;
}

export interface AttachDeps {
  tty: Tty;
  open?: (opts: TerminalClientOptions) => TerminalClient;
  connect?: (opts: ClientOptions) => Promise<Connection>;
}

/** Leave the alternate screen and reset modes the agent may have turned on (mouse, paste, cursor). */
const RESTORE =
  '\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?25h\x1b[0m\x1b[?1049l';

/**
 * `capi run attach`: the run's pty in this terminal, raw passthrough (§7.8). Every byte goes to the
 * agent except Ctrl+], which detaches. The snapshot redraws the screen first, so attaching mid-run
 * shows what the agent shows.
 */
export async function runAttach(
  args: readonly string[],
  io: LocalIo,
  deps: AttachDeps,
): Promise<number> {
  const ref = args.find((a) => !a.startsWith('-'));
  if (ref === undefined) throw new CaptainError('usage', 'which run?', `usage: ${ATTACH_USAGE}`);
  if (!deps.tty.isTTY) {
    throw new CaptainError(
      'usage',
      'capi run attach needs an interactive terminal',
      'use `capi run screen <run>` to read the screen from a script',
    );
  }
  const base = {
    socketPath: socketPath(io.env),
    buildHash: buildHash(io.env),
    clientVersion: buildHash(io.env),
    credential: credential(io.env, (p) => io.readFile(p)),
  };
  // The attach frame takes a full id; resolve short ids and refuse ended runs with a clear message.
  const conn = await (deps.connect ?? connect)(base);
  let runId: string;
  try {
    const { run } = METHODS['run.get'].result.parse(await conn.call('run.get', { id: ref }, {}));
    runId = run.id;
  } finally {
    conn.close();
  }

  const tty = deps.tty;
  return new Promise<number>((resolve) => {
    let done = false;
    const cleanups: (() => void)[] = [];
    const finish = (code: number, message?: string): void => {
      if (done) return;
      done = true;
      for (const c of cleanups) c();
      client.close();
      tty.setRaw(false);
      tty.write(RESTORE);
      if (message !== undefined) io.stderr(`${message}\n`);
      resolve(code);
    };

    tty.write('\x1b[?1049h\x1b[H\x1b[2J');
    tty.setRaw(true);
    const client = (deps.open ?? openTerminal)({
      ...base,
      runId,
      cols: tty.cols(),
      rows: tty.rows(),
      onSnapshot: (ansi) => {
        tty.write('\x1b[H\x1b[2J\x1b[3J');
        tty.write(ansi);
      },
      onOutput: (bytes) => {
        tty.write(bytes);
      },
      onEnded: ({ state, exitCode }) => {
        finish(0, `run ${ref} ended (${state}${exitCode === null ? '' : `, exit ${exitCode}`})`);
      },
      onError: (message) => {
        finish(1, `capi run attach: ${message}`);
      },
    });

    cleanups.push(
      tty.onData((chunk) => {
        const at = chunk.indexOf(DETACH_BYTE);
        if (at === -1) {
          client.input(chunk);
          return;
        }
        if (at > 0) client.input(chunk.subarray(0, at));
        finish(0, `detached from ${ref}; the agent keeps running`);
      }),
      tty.onResize(() => {
        client.resize(tty.cols(), tty.rows());
      }),
    );
  });
}

/** The streams `processTty` needs: process.stdin/stdout, or fakes in tests. */
export interface TtyStreams {
  stdin: {
    isTTY?: boolean;
    setRawMode?: (on: boolean) => unknown;
    resume(): unknown;
    pause(): unknown;
    on(ev: 'data', fn: (b: Buffer) => void): unknown;
    off(ev: 'data', fn: (b: Buffer) => void): unknown;
  };
  stdout: {
    isTTY?: boolean;
    columns?: number | undefined;
    rows?: number | undefined;
    write(d: string | Uint8Array): unknown;
    on(ev: 'resize', fn: () => void): unknown;
    off(ev: 'resize', fn: () => void): unknown;
  };
}

/** The process's own terminal. Only `bin` paths use the defaults; tests pass their own streams. */
export function processTty(streams: TtyStreams = process): Tty {
  const { stdin, stdout } = streams;
  return {
    isTTY: stdin.isTTY === true && stdout.isTTY === true,
    // A terminal that reports no size gets the classic 80×24 rather than a 0-sized pty.
    cols: () => stdout.columns ?? 80,
    rows: () => stdout.rows ?? 24,
    write: (d) => {
      stdout.write(d);
    },
    setRaw: (on) => {
      stdin.setRawMode?.(on);
      if (on) stdin.resume();
      else stdin.pause();
    },
    onData: (fn) => {
      const h = (b: Buffer): void => {
        fn(new Uint8Array(b.buffer, b.byteOffset, b.byteLength));
      };
      stdin.on('data', h);
      return () => stdin.off('data', h);
    },
    onResize: (fn) => {
      stdout.on('resize', fn);
      return () => stdout.off('resize', fn);
    },
  };
}
