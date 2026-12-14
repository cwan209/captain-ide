import { encodeTerminalFrame } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { TerminalSession, snapshotAnsi, splitFirstJsonFrame } from '../src/main/terminalSession.ts';
import type { PortToPage } from '../src/shared/bridge.ts';
import { FakeDaemon, until, welcome } from './fakeDaemon.ts';

const enc = new TextEncoder();
const dec = new TextDecoder();
const fakes: FakeDaemon[] = [];
afterEach(async () => {
  for (const f of fakes.splice(0)) await f.close();
});

function snapshotPayload(ansi: string): Uint8Array {
  const header = enc.encode(JSON.stringify({ cols: 80, rows: 24, seq: 10 }));
  const body = enc.encode(ansi);
  const out = new Uint8Array(4 + header.length + body.length);
  new DataView(out.buffer).setUint32(0, header.length, false);
  out.set(header, 4);
  out.set(body, 4 + header.length);
  return out;
}

test('snapshotAnsi drops the header; splitFirstJsonFrame keeps trailing binary bytes', () => {
  expect(dec.decode(snapshotAnsi(snapshotPayload('hello')))).toBe('hello');
  const json = enc.encode(JSON.stringify({ t: 'welcome' }));
  const buf = new Uint8Array(4 + json.length + 3);
  new DataView(buf.buffer).setUint32(0, json.length, false);
  buf.set(json, 4);
  buf.set([9, 9, 9], 4 + json.length);
  const split = splitFirstJsonFrame(buf);
  expect(split?.message).toEqual({ t: 'welcome' });
  expect([...(split?.rest ?? [])]).toEqual([9, 9, 9]);
  expect(splitFirstJsonFrame(buf.subarray(0, 6))).toBeNull();
});

test('attach, snapshot, output, input, lagged re-attach, ended', async () => {
  let attaches = 0;
  const inputs: string[] = [];
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') {
      expect(f['mode']).toBe('terminal');
      FakeDaemon.send(sock, welcome);
    }
    if (f['t'] === 'attach') {
      attaches += 1;
      // Snapshot in the same write as nothing else: exercises the JSON/binary split.
      sock.write(encodeTerminalFrame('snapshot', snapshotPayload(`screen${attaches}`)));
      if (attaches === 1) {
        sock.write(encodeTerminalFrame('output', enc.encode('live')));
        sock.write(encodeTerminalFrame('lagged'));
      } else {
        sock.write(
          encodeTerminalFrame(
            'ended',
            enc.encode(JSON.stringify({ state: 'exited', exitCode: 0 })),
          ),
        );
      }
      sock.on('data', (chunk: Buffer) => {
        // After hello+attach the client sends binary input frames: [3][len][bytes].
        if (chunk[0] === 3) inputs.push(dec.decode(chunk.subarray(5)));
      });
    }
  });
  fakes.push(fake);
  await fake.listen();

  const got: PortToPage[] = [];
  const s = new TerminalSession({
    socketPath: fake.path,
    buildHash: 'test',
    clientVersion: '0',
    credential: () => undefined,
    runId: 'r_019b1c2e000070008000000100000001',
    cols: 100,
    rows: 30,
    send: (m) => got.push(m),
  });
  s.start();
  await until(() => got.some((m) => m.type === 'ended'));
  const text = got.map((m) =>
    m.type === 'snapshot' || m.type === 'output' ? `${m.type}:${dec.decode(m.data)}` : m.type,
  );
  expect(text).toEqual(['snapshot:screen1', 'output:live', 'lagged', 'snapshot:screen2', 'ended']);
  expect(fake.received.find((f) => (f as { t: string }).t === 'attach')).toMatchObject({
    cols: 100,
    rows: 30,
  });

  s.fromPage({ type: 'input', data: enc.encode('ls\r') });
  await until(() => inputs.length > 0);
  expect(inputs[0]).toBe('ls\r');
  s.close();
});

test('a rejected terminal connection reports an error', async () => {
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') {
      FakeDaemon.send(sock, { t: 'reject', error: { code: 'forbidden', message: 'no run' } });
    }
  });
  fakes.push(fake);
  await fake.listen();
  const got: PortToPage[] = [];
  const s = new TerminalSession({
    socketPath: fake.path,
    buildHash: 'test',
    clientVersion: '0',
    credential: () => undefined,
    runId: 'r_019b1c2e000070008000000100000001',
    cols: 80,
    rows: 24,
    send: (m) => got.push(m),
  });
  s.start();
  await until(() => got.length > 0);
  expect(got[0]).toEqual({ type: 'error', message: 'no run' });
});
