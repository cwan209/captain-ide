import type { MethodName, ParamsOf, ResultOf, RunId, Transport } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import {
  KeyframeReplay,
  nearestKeyframe,
  wholeUtf8,
  type KeyframeInfo,
} from '../src/shared/terminal/keyframeReplay.ts';
import { createMockTransport, fixtureId } from '../src/transport/mock/index.ts';

const RUN = fixtureId('r', 4) as RunId;
const LOG = new TextEncoder().encode('0123456789中文abcdefghij');
const KFS: KeyframeInfo[] = [
  { offset: 4, cols: 80, rows: 24, takenAt: '2026-12-17T00:00:00.000Z' },
  { offset: 16, cols: 100, rows: 30, takenAt: '2026-12-17T00:05:00.000Z' },
];

const b64 = (bytes: Uint8Array) => btoa(String.fromCharCode(...bytes));

/** A daemon with LOG and KFS, counting calls; run.log hands out at most 5 bytes a call. */
function daemon() {
  const calls: { method: string; params: unknown }[] = [];
  const base = createMockTransport();
  const handlers: Partial<Record<MethodName, (p: never) => unknown>> = {
    'run.keyframes': () => ({ keyframes: KFS }),
    'run.keyframe': (p: ParamsOf<'run.keyframe'>) => {
      const k = nearestKeyframe(KFS, p.at);
      return { keyframe: k === null ? null : { ...k, data: `<screen@${k.offset}>` } };
    },
    'run.log': (p: ParamsOf<'run.log'>) => {
      const offset = p.offset ?? 0;
      const slice = LOG.subarray(offset, offset + Math.min(5, p.limit ?? 5));
      const next = offset + slice.length;
      return {
        data: b64(slice),
        offset,
        nextOffset: next,
        size: LOG.length,
        eof: next >= LOG.length,
      };
    },
  };
  const transport: Transport = {
    ...base,
    call: <M extends MethodName>(method: M, params: ParamsOf<M>) => {
      calls.push({ method, params });
      const h = handlers[method];
      if (h === undefined) return base.call(method, params);
      return Promise.resolve(h(params as never) as ResultOf<M>);
    },
  };
  return { transport, calls };
}

describe('keyframe replay', () => {
  test('nearestKeyframe picks the last one at or before the offset', () => {
    expect(nearestKeyframe(KFS, 3)).toBeNull();
    expect(nearestKeyframe(KFS, 4)?.offset).toBe(4);
    expect(nearestKeyframe(KFS, 15)?.offset).toBe(4);
    expect(nearestKeyframe([...KFS].reverse(), 99)?.offset).toBe(16);
  });

  test('wholeUtf8 drops only a cut-off trailing character', () => {
    const e = new TextEncoder();
    const full = e.encode('a中😀');
    expect(wholeUtf8(full)).toEqual(full);
    expect(wholeUtf8(full.subarray(0, 6))).toEqual(e.encode('a中'));
    expect(wholeUtf8(full.subarray(0, 3))).toEqual(e.encode('a'));
    expect(wholeUtf8(full.subarray(0, 1))).toEqual(e.encode('a'));
    expect(wholeUtf8(new Uint8Array([0x80, 0x80]))).toEqual(new Uint8Array([0x80, 0x80]));
    expect(wholeUtf8(new Uint8Array(0))).toEqual(new Uint8Array(0));
  });

  test('a seek draws the nearest keyframe and only the log after it', async () => {
    const { transport, calls } = daemon();
    const list = await KeyframeReplay.list(transport, RUN);
    const r = new KeyframeReplay(transport, RUN, list);

    const end = await r.frame(LOG.length);
    expect(end).toMatchObject({ cols: 100, rows: 30, screen: '<screen@16>' });
    expect(new TextDecoder().decode(end.tail)).toBe('abcdefghij');
    // Nothing before the keyframe was read.
    const reads = calls.filter((c) => c.method === 'run.log').map((c) => c.params);
    expect(reads.every((p) => (p as { offset: number }).offset >= 16)).toBe(true);

    // Back within the same segment: no new reads.
    const before = calls.length;
    const mid = await r.frame(18);
    expect(new TextDecoder().decode(mid.tail)).toBe('ab');
    expect(calls.length).toBe(before);

    // An earlier segment, across the multi-byte characters.
    const early = await r.frame(16);
    expect(early.screen).toBe('<screen@16>');
    const seg = await r.frame(13);
    expect(seg).toMatchObject({ cols: 80, rows: 24, screen: '<screen@4>' });
    expect(new TextDecoder().decode(seg.tail)).toBe('456789中');

    // A position inside 文 stops before it.
    expect(new TextDecoder().decode((await r.frame(15)).tail)).toBe('456789中');

    // Before the first keyframe: a blank screen at the first keyframe's size, log from 0.
    const start = await r.frame(2);
    expect(start).toMatchObject({ cols: 80, rows: 24, screen: '' });
    expect(new TextDecoder().decode(start.tail)).toBe('01');
  });

  test('concurrent seeks do not mix their bytes', async () => {
    const { transport } = daemon();
    const r = new KeyframeReplay(transport, RUN, KFS);
    const [a, b] = await Promise.all([r.frame(LOG.length), r.frame(20)]);
    expect(new TextDecoder().decode(a.tail)).toBe('abcdefghij');
    expect(new TextDecoder().decode(b.tail)).toBe('abcd');
  });

  test('a daemon without keyframes (mock, or before 1.4.0) lists none', async () => {
    const mock = createMockTransport();
    expect(await KeyframeReplay.list(mock, RUN)).toEqual([]);
    expect(await mock.call('run.keyframe', { id: RUN, at: 0 })).toEqual({ keyframe: null });
    const old: Transport = {
      ...mock,
      call: () => Promise.reject(new Error('unknown method run.keyframes')),
    };
    expect(await KeyframeReplay.list(old, RUN)).toEqual([]);
  });

  test('a keyframe gone from disk is an error, not a wrong screen', async () => {
    const { transport } = daemon();
    const gone: Transport = {
      ...transport,
      call: <M extends MethodName>(method: M, params: ParamsOf<M>) =>
        method === 'run.keyframe'
          ? Promise.resolve({ keyframe: null } as ResultOf<M>)
          : transport.call(method, params),
    };
    const r = new KeyframeReplay(gone, RUN, KFS);
    await expect(r.frame(10)).rejects.toThrow('keyframe at 4 is gone');
  });
});
