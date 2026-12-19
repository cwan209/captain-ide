// A run's terminal takes keystrokes as the person. Only the user key may attach: an agent (prompt
// injected, the sandbox lets it reach the socket) or any process without a credential must not
// type into Captain's or another run's terminal. A client's terminal size is bounded, so a resize
// of 65535 x 65535 can't make the daemon allocate ~100 GB. TS is frozen with both bugs.
import { readFileSync } from 'node:fs';
import { createConnection, type Socket } from 'node:net';
import { join } from 'node:path';
import {
  decodeSnapshot,
  encodeFrame,
  encodeResize,
  encodeTerminalFrame,
  FrameDecoder,
  PROTOCOL_VERSION,
  type Run,
  type Task,
  TerminalFrameDecoder,
} from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Conn {
  sock: Socket;
  /** Everything received so far. */
  bytes(): Uint8Array;
  closed: Promise<void>;
}

async function terminalHello(w: World, credential?: unknown): Promise<Conn> {
  const sock = createConnection(join(w.home, 'captaind.sock'));
  await new Promise<void>((resolve, reject) => {
    sock.once('connect', resolve);
    sock.once('error', reject);
  });
  let buf = new Uint8Array(0);
  sock.on('data', (d: Buffer) => {
    const next = new Uint8Array(buf.length + d.length);
    next.set(buf);
    next.set(d, buf.length);
    buf = next;
  });
  const closed = new Promise<void>((resolve) =>
    sock.once('close', () => {
      resolve();
    }),
  );
  sock.write(
    encodeFrame({
      t: 'hello',
      protocol: PROTOCOL_VERSION,
      buildHash: 'dev',
      client: { kind: 'cli', version: '0' },
      mode: 'terminal',
      ...(credential === undefined ? {} : { credential }),
    }),
  );
  const conn = { sock, bytes: () => buf, closed };
  const welcome = await firstJson(conn);
  expect(welcome).toMatchObject({ t: 'welcome' });
  return conn;
}

async function firstJson(conn: Conn, ms = 5_000): Promise<unknown> {
  const end = Date.now() + ms;
  for (;;) {
    const dec = new FrameDecoder();
    dec.feed(conn.bytes());
    const msg = dec.next();
    if (msg !== undefined) return msg;
    if (Date.now() > end) throw new Error('no frame');
    await new Promise((r) => setTimeout(r, 20));
  }
}

/** Terminal frames after the welcome. */
async function terminalFrames(conn: Conn, want: number, ms = 5_000) {
  const end = Date.now() + ms;
  for (;;) {
    const dec = new FrameDecoder();
    dec.feed(conn.bytes());
    dec.next();
    const frames = new TerminalFrameDecoder().push(dec.takeRest());
    if (frames.length >= want) return frames;
    if (Date.now() > end) throw new Error(`fewer than ${want} terminal frames`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function attachWithKeys(conn: Conn, runId: string, keys: string): void {
  // One write: keystrokes right behind the attach, as a client in a hurry would send them.
  const attach = encodeFrame({ t: 'attach', runId, cols: 80, rows: 24 });
  const input = encodeTerminalFrame('input', new TextEncoder().encode(keys));
  const out = new Uint8Array(attach.length + input.length);
  out.set(attach);
  out.set(input, attach.length);
  conn.sock.write(out);
}

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')(
  'run terminals: only the user attaches',
  { timeout: 120_000 },
  () => {
    test('no credential is refused; the user key attaches; sizes are bounded', async () => {
      const w = await world({ agents: { worker: 'idle' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Typed into'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 60s`;

      const outsider = await terminalHello(w);
      attachWithKeys(outsider, run.id, 'injected\r');
      await Promise.race([
        outsider.closed,
        new Promise((_, reject) =>
          setTimeout(() => {
            reject(new Error('attach without the user key was not refused'));
          }, 10_000),
        ),
      ]);
      const dec = new FrameDecoder();
      dec.feed(outsider.bytes());
      expect(dec.next()).toMatchObject({ t: 'welcome' });
      expect(dec.next()).toMatchObject({ t: 'reject', error: { code: 'forbidden' } });

      // The user key attaches and gets the screen.
      const key = readFileSync(join(w.home, 'user.key'), 'utf8').trim();
      const user = await terminalHello(w, { kind: 'user', key });
      attachWithKeys(user, run.id, '');
      const [snapshot] = await terminalFrames(user, 1);
      expect(snapshot?.type).toBe('snapshot');

      // 65535 x 65535 is clamped: unclamped, the screen's allocation takes the daemon down.
      user.sock.write(encodeResize(65_535, 65_535));
      const again = await terminalHello(w, { kind: 'user', key });
      again.sock.write(encodeFrame({ t: 'attach', runId: run.id, cols: 1000, rows: 1000 }));
      const [snap] = await terminalFrames(again, 1);
      expect(snap?.type).toBe('snapshot');
      const size = decodeSnapshot(snap?.payload ?? new Uint8Array(0));
      expect(size.cols).toBeLessThanOrEqual(1000);
      expect(size.rows).toBeLessThanOrEqual(1000);
      expect(await w.capJson<{ actor: string }>`whoami`).toMatchObject({ actor: 'user' });

      user.sock.destroy();
      again.sock.destroy();
      expect(
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('injected')),
      ).toBe(false);
      await w.cap`run stop ${run.id} --yes`;
    });
  },
);
