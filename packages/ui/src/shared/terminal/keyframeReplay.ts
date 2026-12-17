import type { ResultOf, RunId, Transport } from '@captain/protocol';

export type KeyframeInfo = ResultOf<'run.keyframes'>['keyframes'][number];

/** What to draw for one replay position: a keyframe's screen, then the log bytes after it. */
export interface ReplayFrame {
  cols: number;
  rows: number;
  /** Serialized screen to write first ('' before the first keyframe: a fresh terminal). */
  screen: string;
  tail: Uint8Array;
}

const CHUNK = 512 * 1024;

export function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/**
 * Drop a UTF-8 sequence cut off at the end: a slider position can land inside a character, and the
 * terminal would hold the stray lead bytes over to the next seek's first write.
 */
export function wholeUtf8(bytes: Uint8Array): Uint8Array {
  let i = bytes.length - 1;
  // At most 3 continuation bytes precede the end of a cut sequence.
  while (i >= 0 && i >= bytes.length - 4 && ((bytes[i] ?? 0) & 0xc0) === 0x80) i--;
  if (i < 0) return bytes;
  const lead = bytes[i] ?? 0;
  const need = lead >= 0xf0 ? 4 : lead >= 0xe0 ? 3 : lead >= 0xc0 ? 2 : 1;
  return bytes.length - i < need ? bytes.subarray(0, i) : bytes;
}

/** The keyframe at or before `at`, or null when `at` is before the first one. */
export function nearestKeyframe(list: readonly KeyframeInfo[], at: number): KeyframeInfo | null {
  let best: KeyframeInfo | null = null;
  for (const k of list) if (k.offset <= at && (best === null || k.offset > best.offset)) best = k;
  return best;
}

/**
 * Seeking a run's replay through its keyframes (§5.3): a position costs one keyframe plus the log
 * from that keyframe on, so a log of any size scrubs without being held whole. The current segment
 * (keyframe and the bytes read after it) is kept, so dragging within it reads nothing twice.
 */
export class KeyframeReplay {
  private segment: { start: number; frame: Omit<ReplayFrame, 'tail'>; bytes: Uint8Array } | null =
    null;
  private readonly transport: Transport;
  private readonly runId: RunId;
  readonly keyframes: readonly KeyframeInfo[];
  /** Seeks run one at a time: two at once would both append to the shared segment. */
  private chain: Promise<unknown> = Promise.resolve();

  constructor(transport: Transport, runId: RunId, keyframes: readonly KeyframeInfo[]) {
    this.transport = transport;
    this.runId = runId;
    this.keyframes = keyframes;
  }

  /** The keyframes of a run; [] when it has none or the daemon predates protocol 1.10.0. */
  static async list(transport: Transport, runId: RunId): Promise<KeyframeInfo[]> {
    try {
      return (await transport.call('run.keyframes', { id: runId })).keyframes;
    } catch {
      return [];
    }
  }

  frame(to: number): Promise<ReplayFrame> {
    const next = this.chain.then(
      () => this.load(to),
      () => this.load(to),
    );
    this.chain = next;
    return next;
  }

  private async load(to: number): Promise<ReplayFrame> {
    const kf = nearestKeyframe(this.keyframes, to);
    const start = kf?.offset ?? 0;
    if (this.segment?.start !== start) {
      let frame: Omit<ReplayFrame, 'tail'>;
      const first = this.keyframes[0];
      if (kf === null) {
        // Before the first keyframe: the run started on a blank screen, at the first one's size.
        frame = { cols: first?.cols ?? 80, rows: first?.rows ?? 24, screen: '' };
      } else {
        const got = (await this.transport.call('run.keyframe', { id: this.runId, at: kf.offset }))
          .keyframe;
        if (got === null) throw new Error(`keyframe at ${kf.offset} is gone`);
        frame = { cols: got.cols, rows: got.rows, screen: got.data };
      }
      this.segment = { start, frame, bytes: new Uint8Array(0) };
    }
    const seg = this.segment;
    while (start + seg.bytes.length < to) {
      const offset = start + seg.bytes.length;
      const chunk = await this.transport.call('run.log', {
        id: this.runId,
        offset,
        limit: Math.min(CHUNK, to - offset),
      });
      const got = fromBase64(chunk.data);
      if (got.length === 0) break;
      const grown = new Uint8Array(seg.bytes.length + got.length);
      grown.set(seg.bytes);
      grown.set(got, seg.bytes.length);
      seg.bytes = grown;
    }
    return { ...seg.frame, tail: wholeUtf8(seg.bytes.subarray(0, Math.max(0, to - start))) };
  }
}
