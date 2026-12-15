import { CaptainError } from '../errors.ts';

/**
 * Length-prefixed JSON frames: [len: u32 big-endian][len bytes of UTF-8 JSON].
 * Pure Uint8Array code so it runs in Node, Electron and the browser.
 */
export const MAX_FRAME_BYTES = 16 * 1024 * 1024;

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });

export function encodeFrame(message: unknown): Uint8Array {
  const body = encoder.encode(JSON.stringify(message));
  if (body.length > MAX_FRAME_BYTES) {
    throw new CaptainError(
      'validation',
      `frame of ${body.length} bytes exceeds ${MAX_FRAME_BYTES}`,
    );
  }
  const out = new Uint8Array(4 + body.length);
  new DataView(out.buffer).setUint32(0, body.length, false);
  out.set(body, 4);
  return out;
}

/**
 * Incremental decoder: feed it whatever chunks the socket delivers, get back the complete
 * messages (parsed JSON, not yet schema-validated). Throws on an oversized or malformed frame;
 * the connection should then be closed, since the stream can't be resynchronised.
 */
export class FrameDecoder {
  private buf: Uint8Array = new Uint8Array(0);

  push(chunk: Uint8Array): unknown[] {
    this.feed(chunk);
    const out: unknown[] = [];
    for (let msg = this.next(); msg !== undefined; msg = this.next()) out.push(msg);
    return out;
  }

  feed(chunk: Uint8Array): void {
    this.buf = concat(this.buf, chunk);
  }

  /**
   * The next complete message, or undefined. Reading one at a time lets a terminal connection
   * switch to binary frames right after `attach` (see takeRest).
   */
  next(): unknown {
    if (this.buf.length < 4) return undefined;
    const len = new DataView(this.buf.buffer, this.buf.byteOffset, 4).getUint32(0, false);
    if (len > MAX_FRAME_BYTES) {
      throw new CaptainError(
        'validation',
        `incoming frame of ${len} bytes exceeds ${MAX_FRAME_BYTES}`,
      );
    }
    if (this.buf.length < 4 + len) return undefined;
    const body = this.buf.subarray(4, 4 + len);
    this.buf = this.buf.slice(4 + len);
    try {
      return JSON.parse(decoder.decode(body)) as unknown;
    } catch {
      throw new CaptainError('validation', 'frame is not valid UTF-8 JSON');
    }
  }

  /** Hand over the unread bytes and stop decoding (the connection switches framing). */
  takeRest(): Uint8Array {
    const rest = this.buf;
    this.buf = new Uint8Array(0);
    return rest;
  }

  /** Bytes received but not yet forming a complete frame. */
  get pending(): number {
    return this.buf.length;
  }
}

export function concat(a: Uint8Array, b: Uint8Array): Uint8Array {
  if (a.length === 0) return b.slice();
  const out = new Uint8Array(a.length + b.length);
  out.set(a, 0);
  out.set(b, a.length);
  return out;
}
