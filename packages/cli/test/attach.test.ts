import { mkdtempSync, rmSync } from 'node:fs';
import { createServer, type Server } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import {
  encodeFrame,
  encodeSnapshot,
  encodeTerminalFrame,
  FrameDecoder,
  TerminalFrameDecoder,
} from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import type { Connection } from '../src/client.ts';
import { EventEmitter } from 'node:events';
import { DETACH_BYTE, processTty, runAttach, type Tty } from '../src/local/attach.ts';
import type { LocalIo } from '../src/local/io.ts';
import { openTerminal, type TerminalClientOptions } from '../src/terminal.ts';

const RUN_ID = `r_${'0'.repeat(24)}42ab42ab`;
const enc = new TextEncoder();
const dec = new TextDecoder();

function fakeRun(): unknown {
  const at = '2026-12-16T00:00:00.000Z';
  return {
    run: {
      id: RUN_ID,
      taskId: null,
      role: 'worker',
      adapter: 'claude-code',
      model: 'opus',
      effort: null,
      cwd: '/tmp',
      sessionRef: null,
      resumedFrom: null,
      state: 'working',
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
      createdAt: at,
      startedAt: at,
      endedAt: null,
    },
  };
}

function fakeTty(): Tty & { out: string; raw: boolean[]; type(s: string): void; resize(): void } {
  let data: ((b: Uint8Array) => void) | null = null;
  let resize: (() => void) | null = null;
  const t = {
    isTTY: true,
    out: '',
    raw: [] as boolean[],
    cols: () => 100,
    rows: () => 30,
    write: (d: string | Uint8Array) => {
      t.out += typeof d === 'string' ? d : dec.decode(d);
    },
    setRaw: (on: boolean) => {
      t.raw.push(on);
    },
    onData: (fn: (b: Uint8Array) => void) => {
      data = fn;
      return () => (data = null);
    },
    onResize: (fn: () => void) => {
      resize = fn;
      return () => (resize = null);
    },
    type: (s: string) => data?.(enc.encode(s)),
    resize: () => resize?.(),
  };
  return t;
}

function io(): LocalIo & { err: () => string } {
  let err = '';
  return {
    env: { CAPTAIN_HOME: '/nonexistent-captain-home' },
    stdout: () => undefined,
    stderr: (t) => (err += t),
    readFile: () => {
      throw new Error('ENOENT');
    },
    readStdin: () => '',
    err: () => err,
  };
}

const stubConnect = (calls: unknown[]) => (): Promise<Connection> =>
  Promise.resolve({
    actor: 'user',
    call: (method, params) => {
      calls.push({ method, params });
      return Promise.resolve(fakeRun());
    },
    close: () => undefined,
  });

describe('capi run attach', () => {
  test('resolves the short id, draws the snapshot, forwards keys, detaches on Ctrl+]', async () => {
    const tty = fakeTty();
    const calls: unknown[] = [];
    const sent: string[] = [];
    const sizes: [number, number][] = [];
    let opened: TerminalClientOptions | null = null;
    let closed = false;
    const p = runAttach(['42ab42ab'], io(), {
      tty,
      connect: stubConnect(calls),
      open: (o) => {
        opened = o;
        return {
          input: (d) => sent.push(typeof d === 'string' ? d : dec.decode(d)),
          resize: (c, r) => sizes.push([c, r]),
          close: () => (closed = true),
        };
      },
    });
    await new Promise((r) => setTimeout(r, 5));
    expect(calls).toEqual([{ method: 'run.get', params: { id: '42ab42ab' } }]);
    const o = opened as TerminalClientOptions | null;
    expect(o?.runId).toBe(RUN_ID);
    expect(o?.cols).toBe(100);
    o?.onSnapshot('hello from claude', { cols: 100, rows: 30 });
    tty.type('ls\r');
    tty.resize();
    tty.type(`q${String.fromCharCode(DETACH_BYTE)}ignored`);
    expect(await p).toBe(0);
    expect(sent).toEqual(['ls\r', 'q']);
    expect(sizes).toEqual([[100, 30]]);
    expect(closed).toBe(true);
    expect(tty.raw).toEqual([true, false]);
    expect(tty.out).toContain('hello from claude');
    expect(tty.out.endsWith('\x1b[?1049l')).toBe(true);
  });

  test('the run ending returns to the shell with its state', async () => {
    const tty = fakeTty();
    const out = io();
    let opened: TerminalClientOptions | null = null;
    const p = runAttach([RUN_ID], out, {
      tty,
      connect: stubConnect([]),
      open: (o) => {
        opened = o;
        return { input: () => undefined, resize: () => undefined, close: () => undefined };
      },
    });
    await new Promise((r) => setTimeout(r, 5));
    (opened as TerminalClientOptions | null)?.onEnded({ state: 'exited', exitCode: 0 });
    expect(await p).toBe(0);
    expect(out.err()).toContain('ended (exited, exit 0)');
  });

  test('refuses without a terminal', async () => {
    const tty = { ...fakeTty(), isTTY: false };
    await expect(runAttach([RUN_ID], io(), { tty, connect: stubConnect([]) })).rejects.toThrow(
      /interactive terminal/,
    );
  });
});

let dir = '';
let server: Server | null = null;
afterEach(() => {
  server?.close();
  server = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
});

describe('terminal client', () => {
  test('hello + attach, snapshot and output out, input and resize in, detach on close', async () => {
    dir = mkdtempSync(join(tmpdir(), 'cap-term-'));
    const path = join(dir, 'captaind.sock');
    const got: unknown[] = [];
    const inputs: string[] = [];
    const serverSaw = new Promise<void>((resolveSaw) => {
      server = createServer((sock) => {
        const json = new FrameDecoder();
        const bin = new TerminalFrameDecoder();
        let jsonFrames = 0;
        sock.on('data', (chunk: Buffer) => {
          let bytes = new Uint8Array(chunk);
          if (jsonFrames < 2) {
            // hello and attach come first; both arrive before any binary frame.
            for (const f of json.push(bytes)) {
              got.push(f);
              jsonFrames++;
            }
            if (jsonFrames < 2) return;
            bytes = new Uint8Array(0);
            sock.write(
              encodeFrame({
                t: 'welcome',
                protocol: '1.0.0',
                buildHash: 'dev',
                actor: 'user',
                daemonEpoch: 1,
              }),
            );
            sock.write(
              encodeTerminalFrame(
                'snapshot',
                encodeSnapshot({ cols: 80, rows: 24, seq: 0, data: 'SNAP' }),
              ),
            );
            sock.write(encodeTerminalFrame('output', enc.encode('OUT')));
          }
          for (const f of bin.push(bytes)) {
            if (f.type === 'input') inputs.push(dec.decode(f.payload));
            if (f.type === 'detach') resolveSaw();
          }
        });
      });
    });
    await new Promise<void>((r) => server?.listen(path, r));

    const screen: string[] = [];
    const client = await new Promise<ReturnType<typeof openTerminal>>((resolve) => {
      const c = openTerminal({
        socketPath: path,
        buildHash: 'dev',
        clientVersion: 'dev',
        runId: RUN_ID,
        cols: 80,
        rows: 24,
        onSnapshot: (a) => screen.push(`snap:${a}`),
        onOutput: (b) => {
          screen.push(`out:${dec.decode(b)}`);
          resolve(c);
        },
        onEnded: () => undefined,
        onError: (m) => screen.push(`err:${m}`),
      });
    });
    expect(screen).toEqual(['snap:SNAP', 'out:OUT']);
    expect(got[0]).toMatchObject({ t: 'hello', mode: 'terminal' });
    expect(got[1]).toEqual({ t: 'attach', runId: RUN_ID, cols: 80, rows: 24 });
    client.input('hi');
    await new Promise((r) => setTimeout(r, 20));
    client.close();
    await serverSaw;
    expect(inputs).toEqual(['hi']);
  });
});

describe('processTty', () => {
  test('wraps stdin/stdout: raw mode, data, resize, size defaults', () => {
    const stdin = Object.assign(new EventEmitter(), {
      isTTY: true,
      raw: [] as boolean[],
      flowing: [] as string[],
      setRawMode(on: boolean) {
        this.raw.push(on);
      },
      resume() {
        this.flowing.push('resume');
      },
      pause() {
        this.flowing.push('pause');
      },
    });
    let written = '';
    const stdout = Object.assign(new EventEmitter(), {
      isTTY: true,
      columns: undefined as number | undefined,
      rows: 40,
      write(d: string | Uint8Array) {
        written += typeof d === 'string' ? d : dec.decode(d);
      },
    });
    const tty = processTty({ stdin, stdout });
    expect(tty.isTTY).toBe(true);
    expect(tty.cols()).toBe(80);
    expect(tty.rows()).toBe(40);
    tty.write('x');
    tty.write(enc.encode('y'));
    expect(written).toBe('xy');
    tty.setRaw(true);
    tty.setRaw(false);
    expect(stdin.raw).toEqual([true, false]);
    expect(stdin.flowing).toEqual(['resume', 'pause']);
    const got: string[] = [];
    const offData = tty.onData((b) => got.push(dec.decode(b)));
    stdin.emit('data', Buffer.from('hi'));
    offData();
    stdin.emit('data', Buffer.from('gone'));
    expect(got).toEqual(['hi']);
    let resized = 0;
    const offResize = tty.onResize(() => resized++);
    stdout.emit('resize');
    offResize();
    stdout.emit('resize');
    expect(resized).toBe(1);
    expect(
      processTty({
        stdin: Object.assign(new EventEmitter(), {
          isTTY: false,
          resume: () => undefined,
          pause: () => undefined,
        }),
        stdout,
      }).isTTY,
    ).toBe(false);
  });
});

describe('terminal client edge cases', () => {
  /** A server that answers hello+attach with `reply` frames (already encoded). */
  async function serveRaw(reply: (attempt: number) => Uint8Array[]): Promise<string> {
    dir = mkdtempSync(join(tmpdir(), 'cap-term-'));
    const path = join(dir, 'captaind.sock');
    let attempt = 0;
    server = createServer((sock) => {
      const json = new FrameDecoder();
      let n = 0;
      sock.on('data', (chunk: Buffer) => {
        if (n >= 2) return;
        n += json.push(new Uint8Array(chunk)).length;
        if (n < 2) return;
        const frames = reply(attempt++);
        // Split the reply in two writes so the client sees a partial first frame.
        const all = Buffer.concat(frames.map((f) => Buffer.from(f)));
        sock.write(all.subarray(0, 3));
        setTimeout(() => sock.write(all.subarray(3)), 5);
      });
      sock.on('error', () => undefined);
    });
    await new Promise<void>((r) => server?.listen(path, r));
    return path;
  }

  const welcome = encodeFrame({
    t: 'welcome',
    protocol: '1.0.0',
    buildHash: 'dev',
    actor: 'user',
    daemonEpoch: 1,
  });

  function client(path: string, log: string[]): ReturnType<typeof openTerminal> {
    return openTerminal({
      socketPath: path,
      buildHash: 'dev',
      clientVersion: 'dev',
      runId: RUN_ID,
      cols: 80,
      rows: 24,
      onSnapshot: (a) => log.push(`snap:${a}`),
      onOutput: (b) => log.push(`out:${dec.decode(b)}`),
      onEnded: (e) => log.push(`ended:${e.state}:${String(e.exitCode)}`),
      onError: (m) => log.push(`err:${m}`),
    });
  }

  const until = async (log: string[], n: number): Promise<void> => {
    for (let i = 0; i < 100 && log.length < n; i++) await new Promise((r) => setTimeout(r, 10));
  };

  test('a reject becomes an error with its message', async () => {
    const path = await serveRaw(() => [
      encodeFrame({
        t: 'reject',
        error: { code: 'not_found', message: 'run has no live terminal' },
      }),
    ]);
    const log: string[] = [];
    client(path, log);
    await until(log, 1);
    expect(log).toEqual(['err:run has no live terminal']);
  });

  test('an attach refused after the welcome (the run ended) is an error, not a bad frame', async () => {
    const reject = encodeFrame({
      t: 'reject',
      error: { code: 'not_found', message: 'run r_1 has no live terminal' },
    });
    // Split mid-frame: the client must wait for the rest instead of reading binary.
    const path = await serveRaw(() => [welcome, reject.subarray(0, 3), reject.subarray(3)]);
    const log: string[] = [];
    client(path, log);
    await until(log, 1);
    expect(log).toEqual(['err:run r_1 has no live terminal']);
  });

  test('ended carries state and exit code; a bad payload still ends', async () => {
    const path = await serveRaw(() => [
      welcome,
      encodeTerminalFrame('ended', enc.encode(JSON.stringify({ state: 'exited', exitCode: 3 }))),
      encodeTerminalFrame('ended', enc.encode('not json')),
    ]);
    const log: string[] = [];
    const c = client(path, log);
    await until(log, 2);
    expect(log).toEqual(['ended:exited:3', 'ended:exited:null']);
    c.resize(100, 30);
    c.close();
    c.close();
  });

  test('lagged re-attaches for a fresh snapshot', async () => {
    const path = await serveRaw((attempt) =>
      attempt === 0
        ? [welcome, encodeTerminalFrame('lagged')]
        : [
            welcome,
            encodeTerminalFrame(
              'snapshot',
              encodeSnapshot({ cols: 80, rows: 24, seq: 9, data: 'AGAIN' }),
            ),
          ],
    );
    const log: string[] = [];
    const c = client(path, log);
    await until(log, 1);
    expect(log).toEqual(['snap:AGAIN']);
    c.close();
  });

  test('garbage from the daemon is reported, not thrown', async () => {
    const path = await serveRaw(() => [welcome, new Uint8Array([99, 0, 0, 0, 0])]);
    const log: string[] = [];
    client(path, log);
    await until(log, 1);
    expect(log).toEqual(['err:bad frame from the daemon']);
  });

  test('no daemon: the socket error is reported', async () => {
    const log: string[] = [];
    client('/nonexistent-captain-home/captaind.sock', log);
    await until(log, 1);
    expect(log[0]).toMatch(/^err:/);
  });
});
