import { CaptainError } from '../errors.ts';
import { MAX_FRAME_BYTES, concat } from './codec.ts';

/**
 * Terminal connections (§9.1): after `hello` (mode=terminal) and `attach`, binary frames
 * [type: u8][len: u32 BE][bytes]. One connection per open terminal so a busy one never blocks another.
 */
export const TerminalFrameType = {
  /** daemon → client: serialized screen to start from; payload format in encodeSnapshot. */
  snapshot: 1,
  /** daemon → client: raw pty output. */
  output: 2,
  /** client → daemon: keystrokes. Only accepted while the client has taken over the run. */
  input: 3,
  /** client → daemon: payload is cols u16 BE, rows u16 BE. */
  resize: 4,
  /** either side: close cleanly. Empty payload. */
  detach: 5,
  /** daemon → client: frames were dropped for this slow client; re-attach for a fresh snapshot. */
  lagged: 6,
  /** daemon → client: the run ended. Payload is UTF-8 JSON { state, exitCode }. */
  ended: 7,
  /**
   * client → daemon, since 1.26.0, only after an attach with `credit`: payload u32 BE, output bytes
   * (snapshot screen bytes included) the client has finished with and may be sent again.
   */
  credit: 8,
} as const;

export type TerminalFrameKind = keyof typeof TerminalFrameType;

export interface TerminalFrame {
  type: TerminalFrameKind;
  payload: Uint8Array;
}

const KIND_BY_CODE = new Map<number, TerminalFrameKind>(
  (Object.entries(TerminalFrameType) as [TerminalFrameKind, number][]).map(([k, v]) => [v, k]),
);

export function encodeTerminalFrame(
  type: TerminalFrameKind,
  payload: Uint8Array = new Uint8Array(0),
): Uint8Array {
  if (payload.length > MAX_FRAME_BYTES) {
    throw new CaptainError('validation', `terminal frame of ${payload.length} bytes is too large`);
  }
  const out = new Uint8Array(5 + payload.length);
  const view = new DataView(out.buffer);
  view.setUint8(0, TerminalFrameType[type]);
  view.setUint32(1, payload.length, false);
  out.set(payload, 5);
  return out;
}

export function encodeResize(cols: number, rows: number): Uint8Array {
  const payload = new Uint8Array(4);
  const view = new DataView(payload.buffer);
  view.setUint16(0, cols, false);
  view.setUint16(2, rows, false);
  return encodeTerminalFrame('resize', payload);
}

export function decodeResize(payload: Uint8Array): { cols: number; rows: number } {
  if (payload.length !== 4) throw new CaptainError('validation', 'resize payload must be 4 bytes');
  const view = new DataView(payload.buffer, payload.byteOffset, 4);
  return { cols: view.getUint16(0, false), rows: view.getUint16(2, false) };
}

export class TerminalFrameDecoder {
  private buf: Uint8Array = new Uint8Array(0);

  push(chunk: Uint8Array): TerminalFrame[] {
    this.buf = concat(this.buf, chunk);
    const out: TerminalFrame[] = [];
    while (this.buf.length >= 5) {
      const view = new DataView(this.buf.buffer, this.buf.byteOffset, 5);
      const code = view.getUint8(0);
      const len = view.getUint32(1, false);
      const type = KIND_BY_CODE.get(code);
      if (type === undefined)
        throw new CaptainError('validation', `unknown terminal frame type ${code}`);
      if (len > MAX_FRAME_BYTES)
        throw new CaptainError('validation', `terminal frame of ${len} bytes is too large`);
      if (this.buf.length < 5 + len) break;
      out.push({ type, payload: this.buf.slice(5, 5 + len) });
      this.buf = this.buf.slice(5 + len);
    }
    return out;
  }
}

export interface TerminalSnapshot {
  cols: number;
  rows: number;
  /** Output position the snapshot includes; output frames continue from here. */
  seq: number;
  /** ANSI that redraws screen and scrollback on a fresh terminal of cols × rows. */
  data: string;
}

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

/** Snapshot payload: [headerLen: u32 BE][header JSON {cols, rows, seq}][ANSI data, UTF-8]. */
export function encodeSnapshot(s: TerminalSnapshot): Uint8Array {
  const header = textEncoder.encode(JSON.stringify({ cols: s.cols, rows: s.rows, seq: s.seq }));
  const body = textEncoder.encode(s.data);
  const out = new Uint8Array(4 + header.length + body.length);
  new DataView(out.buffer).setUint32(0, header.length, false);
  out.set(header, 4);
  out.set(body, 4 + header.length);
  return out;
}

export function decodeSnapshot(payload: Uint8Array): TerminalSnapshot {
  if (payload.length < 4) throw new CaptainError('validation', 'snapshot payload too short');
  const len = new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0, false);
  if (4 + len > payload.length)
    throw new CaptainError('validation', 'snapshot header overruns payload');
  const header: unknown = JSON.parse(textDecoder.decode(payload.subarray(4, 4 + len)));
  const h =
    typeof header === 'object' && header !== null ? (header as Record<string, unknown>) : {};
  const { cols, rows, seq } = h;
  if (typeof cols !== 'number' || typeof rows !== 'number' || typeof seq !== 'number') {
    throw new CaptainError('validation', 'snapshot header must have cols, rows, seq');
  }
  return { cols, rows, seq, data: textDecoder.decode(payload.subarray(4 + len)) };
}
