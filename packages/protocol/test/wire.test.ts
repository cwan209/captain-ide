import { describe, expect, test } from 'vitest';
import {
  CaptainError,
  ClientFrameSchema,
  decodeResize,
  encodeFrame,
  decodeSnapshot,
  encodeResize,
  encodeSnapshot,
  encodeTerminalFrame,
  FrameDecoder,
  MAX_FRAME_BYTES,
  newId,
  ServerFrameSchema,
  TerminalFrameDecoder,
} from '../src/index.ts';

describe('control frames', () => {
  test('round trip, delivered one byte at a time', () => {
    const msgs = [
      { t: 'req', id: 1, method: 'task.get', params: { id: 't_7f3a' } },
      { a: 'ünïcödé ✓' },
    ];
    const bytes = new Uint8Array([...encodeFrame(msgs[0]), ...encodeFrame(msgs[1])]);
    const dec = new FrameDecoder();
    const out: unknown[] = [];
    for (const b of bytes) out.push(...dec.push(new Uint8Array([b])));
    expect(out).toEqual(msgs);
    expect(dec.pending).toBe(0);
  });

  test('several frames in one chunk', () => {
    const dec = new FrameDecoder();
    const chunk = new Uint8Array([...encodeFrame(1), ...encodeFrame(2), ...encodeFrame(3)]);
    expect(dec.push(chunk)).toEqual([1, 2, 3]);
  });

  test('oversized length prefix is rejected before buffering the body', () => {
    const header = new Uint8Array(4);
    new DataView(header.buffer).setUint32(0, MAX_FRAME_BYTES + 1, false);
    expect(() => new FrameDecoder().push(header)).toThrow(CaptainError);
  });

  test('malformed JSON is rejected', () => {
    const body = new TextEncoder().encode('{nope');
    const frame = new Uint8Array(4 + body.length);
    new DataView(frame.buffer).setUint32(0, body.length, false);
    frame.set(body, 4);
    expect(() => new FrameDecoder().push(frame)).toThrow(/valid UTF-8 JSON/);
  });

  test('client and server frame schemas', () => {
    const runId = newId('run');
    expect(
      ClientFrameSchema.parse({
        t: 'hello',
        protocol: '0.1.0',
        buildHash: 'abc',
        client: { kind: 'cli', version: '0.0.0' },
        credential: { kind: 'run', runId, token: 'x'.repeat(32) },
        mode: 'control',
      }).t,
    ).toBe('hello');
    expect(
      ClientFrameSchema.safeParse({
        t: 'req',
        id: 1,
        method: 'x.y',
        params: {},
        opts: { dryRun: true },
      }).success,
    ).toBe(true);
    expect(ClientFrameSchema.safeParse({ t: 'nope' }).success).toBe(false);
    expect(
      ServerFrameSchema.safeParse({ t: 'res', id: 1, ok: true, result: { a: 1 } }).success,
    ).toBe(true);
    expect(
      ServerFrameSchema.safeParse({
        t: 'res',
        id: 1,
        ok: false,
        error: { code: 'conflict', message: 'stale' },
      }).success,
    ).toBe(true);
    expect(
      ServerFrameSchema.safeParse({
        t: 'welcome',
        protocol: '0',
        buildHash: 'h',
        actor: `run:${runId}`,
        daemonEpoch: 3,
      }).success,
    ).toBe(true);
  });
});

describe('terminal frames', () => {
  test('round trip across split chunks', () => {
    const out = new TextEncoder().encode('\x1b[31mred\x1b[0m');
    const bytes = new Uint8Array([
      ...encodeTerminalFrame('output', out),
      ...encodeResize(120, 40),
      ...encodeTerminalFrame('detach'),
    ]);
    const dec = new TerminalFrameDecoder();
    const frames = [...dec.push(bytes.subarray(0, 7)), ...dec.push(bytes.subarray(7))];
    expect(frames.map((f) => f.type)).toEqual(['output', 'resize', 'detach']);
    expect(frames[0]!.payload).toEqual(out);
    expect(decodeResize(frames[1]!.payload)).toEqual({ cols: 120, rows: 40 });
  });

  test('unknown type is rejected', () => {
    expect(() => new TerminalFrameDecoder().push(new Uint8Array([99, 0, 0, 0, 0]))).toThrow(
      /unknown terminal frame/,
    );
  });
});

describe('terminal payloads', () => {
  test('a resize reads back, and a wrong length is refused', () => {
    const [frame] = new TerminalFrameDecoder().push(encodeResize(120, 40));
    expect(frame?.type).toBe('resize');
    expect(decodeResize(frame?.payload ?? new Uint8Array())).toEqual({ cols: 120, rows: 40 });
    expect(() => decodeResize(new Uint8Array(3))).toThrow(CaptainError);
  });

  test('a snapshot reads back, and a broken one is refused', () => {
    const snapshot = { cols: 80, rows: 24, seq: 7, data: '\u001b[1m中文\u001b[0m' };
    const bytes = encodeSnapshot(snapshot);
    expect(decodeSnapshot(bytes)).toEqual(snapshot);
    expect(() => decodeSnapshot(bytes.subarray(0, 3))).toThrow(/too short/);
    expect(() => decodeSnapshot(bytes.subarray(0, 10))).toThrow(/overruns/);
  });
});
