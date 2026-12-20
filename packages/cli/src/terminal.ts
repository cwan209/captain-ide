import { connect as netConnect, type Socket } from 'node:net';
import {
  type Credential,
  decodeSnapshot,
  encodeFrame,
  encodeResize,
  encodeTerminalFrame,
  PROTOCOL_VERSION,
  TerminalFrameDecoder,
} from '@captain/protocol';

export interface TerminalClientOptions {
  socketPath: string;
  buildHash: string;
  clientVersion: string;
  credential?: Credential | undefined;
  /** Full run id: the attach frame does not resolve short ids. */
  runId: string;
  cols: number;
  rows: number;
  /** Fresh screen: the snapshot's ANSI, to be written to a cleared terminal of cols × rows. */
  onSnapshot(ansi: string, size: { cols: number; rows: number }): void;
  onOutput(bytes: Uint8Array): void;
  onEnded(info: { state: string; exitCode: number | null }): void;
  onError(message: string): void;
  connect?: (path: string) => Socket;
}

export interface TerminalClient {
  input(data: string | Uint8Array): void;
  resize(cols: number, rows: number): void;
  close(): void;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

/**
 * Splits the first length-prefixed JSON frame (welcome or reject) off a buffer. What follows it is
 * already binary terminal frames, so a plain FrameDecoder can't be used here.
 */
export function splitFirstJsonFrame(
  buf: Uint8Array,
): { message: unknown; rest: Uint8Array } | null {
  if (buf.length < 4) return null;
  const len = new DataView(buf.buffer, buf.byteOffset, 4).getUint32(0, false);
  if (buf.length < 4 + len) return null;
  const message: unknown = JSON.parse(dec.decode(buf.subarray(4, 4 + len)));
  return { message, rest: buf.slice(4 + len) };
}

/**
 * One terminal connection to captaind (§9.1), shared by `capi run attach` and `capi tui`.
 * On `lagged` the daemon dropped us for being slow; re-attach for a fresh snapshot.
 */
export function openTerminal(opts: TerminalClientOptions): TerminalClient {
  let socket: Socket | null = null;
  let closed = false;
  let size = { cols: opts.cols, rows: opts.rows };
  const connectFn = opts.connect ?? ((p: string) => netConnect(p));

  const attach = (): void => {
    if (closed) return;
    const s = connectFn(opts.socketPath);
    socket = s;
    let pre: Uint8Array | null = new Uint8Array(0);
    let awaitingAttach: Uint8Array | null = null;
    const frames = new TerminalFrameDecoder();

    s.on('connect', () => {
      s.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: opts.buildHash,
          client: { kind: 'cli', version: opts.clientVersion },
          ...(opts.credential === undefined ? {} : { credential: opts.credential }),
          mode: 'terminal',
        }),
      );
      s.write(encodeFrame({ t: 'attach', runId: opts.runId, ...size }));
    });

    s.on('data', (chunk: Buffer) => {
      let bytes: Uint8Array = new Uint8Array(chunk);
      try {
        if (pre !== null) {
          const joined = new Uint8Array(pre.length + bytes.length);
          joined.set(pre);
          joined.set(bytes, pre.length);
          const split = splitFirstJsonFrame(joined);
          if (split === null) {
            pre = joined;
            return;
          }
          pre = null;
          if (!isFrame(split.message, 'welcome')) {
            opts.onError(rejectMessage(split.message));
            close();
            return;
          }
          bytes = split.rest;
          awaitingAttach = new Uint8Array(0);
        }
        // The attach itself can be refused (a run that ended, a bad id): the daemon answers with a
        // JSON reject frame where the first binary frame would be. JSON frames start with a u32
        // length (first byte 0 below 16 MiB); binary frames with their type byte, never 0.
        if (awaitingAttach !== null && bytes.length > 0) {
          const joined = new Uint8Array(awaitingAttach.length + bytes.length);
          joined.set(awaitingAttach);
          joined.set(bytes, awaitingAttach.length);
          if (joined[0] === 0) {
            const split = splitFirstJsonFrame(joined);
            if (split === null) {
              awaitingAttach = joined;
              return;
            }
            opts.onError(rejectMessage(split.message));
            close();
            return;
          }
          awaitingAttach = null;
          bytes = joined;
        }
        for (const f of frames.push(bytes)) {
          switch (f.type) {
            case 'snapshot': {
              const snap = decodeSnapshot(f.payload);
              opts.onSnapshot(snap.data, { cols: snap.cols, rows: snap.rows });
              break;
            }
            case 'output':
              opts.onOutput(f.payload);
              break;
            case 'lagged':
              s.destroy();
              if (socket === s) attach();
              return;
            case 'ended':
              opts.onEnded(parseEnded(f.payload));
              break;
            case 'detach':
            case 'input':
            case 'resize':
            case 'credit':
              break;
          }
        }
      } catch {
        opts.onError('bad frame from the daemon');
        s.destroy();
      }
    });

    s.on('error', (err) => {
      if (socket === s && !closed) opts.onError(err.message);
    });
  };

  const close = (): void => {
    if (closed) return;
    closed = true;
    socket?.end(encodeTerminalFrame('detach'));
    socket = null;
  };

  attach();
  return {
    input(data) {
      socket?.write(
        encodeTerminalFrame('input', typeof data === 'string' ? enc.encode(data) : data),
      );
    },
    resize(cols, rows) {
      size = { cols, rows };
      socket?.write(encodeResize(cols, rows));
    },
    close,
  };
}

function isFrame(m: unknown, t: string): boolean {
  return typeof m === 'object' && m !== null && 't' in m && m.t === t;
}

function rejectMessage(m: unknown): string {
  if (typeof m === 'object' && m !== null && 'error' in m) {
    const e = m.error;
    if (typeof e === 'object' && e !== null && 'message' in e && typeof e.message === 'string') {
      return e.message;
    }
  }
  return 'the daemon refused the terminal connection';
}

function parseEnded(payload: Uint8Array): { state: string; exitCode: number | null } {
  try {
    const v: unknown = JSON.parse(dec.decode(payload));
    if (typeof v === 'object' && v !== null) {
      const state = 'state' in v && typeof v.state === 'string' ? v.state : 'exited';
      const exitCode = 'exitCode' in v && typeof v.exitCode === 'number' ? v.exitCode : null;
      return { state, exitCode };
    }
  } catch {
    // An unreadable payload still means the run ended.
  }
  return { state: 'exited', exitCode: null };
}
