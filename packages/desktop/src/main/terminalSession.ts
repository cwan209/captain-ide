import { createConnection, type Socket } from 'node:net';
import {
  PROTOCOL_VERSION,
  TerminalFrameDecoder,
  encodeFrame,
  encodeResize,
  encodeTerminalFrame,
  type Credential,
} from '@captain/protocol';
import type { PageToPort, PortToPage } from '../shared/bridge.ts';

export interface TerminalSessionOptions {
  socketPath: string;
  buildHash: string;
  clientVersion: string;
  credential: () => Credential | undefined;
  runId: string;
  cols: number;
  rows: number;
  /** To the page's MessagePort. */
  send: (msg: PortToPage) => void;
  connect?: (path: string) => Socket;
}

const dec = new TextDecoder();

/**
 * Snapshot payload, as captaind writes it: [headerLen u32 BE][JSON {cols, rows, seq}][ANSI].
 * Only the ANSI part goes to the page. Mirrors protocol's decodeSnapshot from line B's PR; switch
 * to that once it is on main.
 */
export function snapshotAnsi(payload: Uint8Array): Uint8Array {
  if (payload.length < 4) return payload;
  const len = new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0, false);
  if (4 + len > payload.length) return payload;
  return payload.subarray(4 + len);
}

/**
 * Splits the first length-prefixed JSON frame (the daemon's welcome or reject) off a buffer. What
 * follows it is already binary terminal frames, so a plain FrameDecoder can't be used here.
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
 * One open terminal: its own socket to the daemon (§9.1), bytes forwarded to a MessagePort without
 * touching the control connection or the event bus (§9.2). A `lagged` daemon frame means we were
 * too slow and the daemon dropped us; re-attach for a fresh snapshot, as the Transport promises.
 */
export class TerminalSession {
  private socket: Socket | null = null;
  private closed = false;
  private size: { cols: number; rows: number };
  private readonly connectFn: (path: string) => Socket;

  constructor(private readonly opts: TerminalSessionOptions) {
    this.size = { cols: opts.cols, rows: opts.rows };
    this.connectFn = opts.connect ?? ((p) => createConnection(p));
  }

  start(): void {
    this.attach();
  }

  fromPage(msg: PageToPort): void {
    switch (msg.type) {
      case 'input':
        this.socket?.write(encodeTerminalFrame('input', msg.data));
        return;
      case 'resize':
        this.size = { cols: msg.cols, rows: msg.rows };
        this.socket?.write(encodeResize(msg.cols, msg.rows));
        return;
      case 'close':
        this.close();
        return;
    }
  }

  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.socket?.end(encodeTerminalFrame('detach'));
    this.socket = null;
  }

  private attach(): void {
    if (this.closed) return;
    const socket = this.connectFn(this.opts.socketPath);
    this.socket = socket;
    let pre: Uint8Array | null = new Uint8Array(0);
    const frames = new TerminalFrameDecoder();

    socket.on('connect', () => {
      const credential = this.opts.credential();
      socket.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: this.opts.buildHash,
          client: { kind: 'desktop', version: this.opts.clientVersion },
          ...(credential === undefined ? {} : { credential }),
          mode: 'terminal',
        }),
      );
      socket.write(encodeFrame({ t: 'attach', runId: this.opts.runId, ...this.size }));
    });

    socket.on('data', (chunk: Buffer) => {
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
          if (!isWelcome(split.message)) {
            this.opts.send({ type: 'error', message: rejectMessage(split.message) });
            this.close();
            return;
          }
          bytes = split.rest;
        }
        for (const f of frames.push(bytes)) {
          switch (f.type) {
            case 'snapshot':
              this.opts.send({ type: 'snapshot', data: snapshotAnsi(f.payload) });
              break;
            case 'output':
              this.opts.send({ type: 'output', data: f.payload });
              break;
            case 'lagged':
              this.opts.send({ type: 'lagged' });
              socket.destroy();
              if (this.socket === socket) this.attach();
              return;
            case 'ended':
              this.opts.send({ type: 'ended', ...parseEnded(f.payload) });
              break;
            case 'detach':
            case 'input':
            case 'resize':
              break;
          }
        }
      } catch {
        this.opts.send({ type: 'error', message: 'bad frame from the daemon' });
        socket.destroy();
      }
    });

    socket.on('error', (err) => {
      if (this.socket === socket) this.opts.send({ type: 'error', message: err.message });
    });
  }
}

function isWelcome(m: unknown): boolean {
  return typeof m === 'object' && m !== null && 't' in m && m.t === 'welcome';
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
    // fall through
  }
  return { state: 'exited', exitCode: null };
}
