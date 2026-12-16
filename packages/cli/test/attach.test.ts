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
import { DETACH_BYTE, runAttach, type Tty } from '../src/local/attach.ts';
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
