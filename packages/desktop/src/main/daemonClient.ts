import { createConnection, type Socket } from 'node:net';
import {
  FrameDecoder,
  PROTOCOL_VERSION,
  ServerFrameSchema,
  encodeFrame,
  type CallOptions,
  type Credential,
  type ErrorBody,
  type Event,
  type TransportStatus,
} from '@captain/protocol';
import type { WireResult } from '../shared/bridge.ts';

export interface DaemonClientOptions {
  socketPath: string;
  buildHash: string;
  clientVersion: string;
  /** Read on every connect, so a rotated key is picked up without restarting the app. */
  credential: () => Credential | undefined;
  /** Delay before reconnect attempt n (1-based). */
  backoffMs?: (attempt: number) => number;
  connect?: (path: string) => Socket;
}

interface LocalSub {
  topics: readonly string[];
  onEvent: (event: Event) => void;
  lastSeq: number | undefined;
  wireId: number | null;
}

type Pending = (r: WireResult) => void;

const unavailable = (message: string): WireResult => ({
  ok: false,
  error: {
    code: 'daemon_unavailable',
    message,
    hint: 'Is captaind running? `capi daemon status`',
  },
});

/** Exponential backoff capped at 10s: the daemon is local, so it is either restarting or down. */
const defaultBackoff = (n: number) => Math.min(10_000, 250 * 2 ** Math.min(n - 1, 6));

/**
 * The one control connection from Electron main to captaind (§9.1, §9.2). It holds no business
 * state: calls pass through, subscriptions are remembered only so they can resume from their last
 * seq after a reconnect.
 */
export class DaemonClient {
  private socket: Socket | null = null;
  private decoder = new FrameDecoder();
  private handshaken = false;
  private nextId = 1;
  private attempt = 0;
  private retryTimer: ReturnType<typeof setTimeout> | null = null;
  private stopped = true;
  private readonly pending = new Map<number, Pending>();
  private readonly subs = new Map<string, LocalSub>();
  private readonly listeners = new Set<(s: TransportStatus) => void>();
  private current: TransportStatus = { state: 'connecting' };
  private hint: string | undefined;
  private readonly backoff: (n: number) => number;
  private readonly connectFn: (path: string) => Socket;

  private readonly opts: DaemonClientOptions;

  constructor(opts: DaemonClientOptions) {
    this.opts = opts;
    this.backoff = opts.backoffMs ?? defaultBackoff;
    this.connectFn = opts.connect ?? ((p) => createConnection(p));
  }

  get status(): TransportStatus {
    return this.current;
  }

  onStatus(listener: (s: TransportStatus) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  start(): void {
    if (!this.stopped) return;
    this.stopped = false;
    this.open();
  }

  stop(): void {
    this.stopped = true;
    if (this.retryTimer !== null) clearTimeout(this.retryTimer);
    this.retryTimer = null;
    this.socket?.destroy();
    this.socket = null;
  }

  call(method: string, params: unknown, opts: CallOptions | undefined): Promise<WireResult> {
    const socket = this.socket;
    if (socket === null || !this.handshaken) {
      return Promise.resolve(unavailable('not connected to the daemon'));
    }
    const id = this.nextId++;
    return new Promise((resolve) => {
      this.pending.set(id, resolve);
      socket.write(
        encodeFrame({ t: 'req', id, method, params, ...(opts === undefined ? {} : { opts }) }),
      );
    });
  }

  subscribe(
    localId: string,
    topics: readonly string[],
    sinceSeq: number | undefined,
    onEvent: (e: Event) => void,
  ): void {
    const sub: LocalSub = { topics, onEvent, lastSeq: sinceSeq, wireId: null };
    this.subs.set(localId, sub);
    if (this.handshaken) this.sendSub(sub);
  }

  unsubscribe(localId: string): void {
    const sub = this.subs.get(localId);
    if (sub === undefined) return;
    this.subs.delete(localId);
    if (sub.wireId !== null && this.handshaken) {
      this.socket?.write(encodeFrame({ t: 'unsub', id: sub.wireId }));
    }
  }

  /** Extra line for the disconnected banner (kickstart.ts); cleared once connected. */
  setHint(hint: string | undefined): void {
    this.hint = hint;
    if (this.current.state === 'disconnected') {
      this.setStatus(this.disconnected(this.current.retryInMs));
    }
  }

  /** Reconnect after `ms` instead of the backoff, e.g. once launchd was asked to start captaind. */
  retrySoon(ms: number): void {
    if (this.stopped || this.socket !== null || this.retryTimer === null) return;
    clearTimeout(this.retryTimer);
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      this.open();
    }, ms);
    if (this.current.state === 'disconnected') this.setStatus(this.disconnected(ms));
  }

  private disconnected(retryInMs: number): TransportStatus {
    return this.hint === undefined
      ? { state: 'disconnected', retryInMs }
      : { state: 'disconnected', retryInMs, hint: this.hint };
  }

  // --- connection ------------------------------------------------------------------------------

  private open(): void {
    this.setStatus({ state: 'connecting' });
    this.decoder = new FrameDecoder();
    this.handshaken = false;
    const socket = this.connectFn(this.opts.socketPath);
    this.socket = socket;
    socket.on('connect', () => {
      const credential = this.opts.credential();
      socket.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: this.opts.buildHash,
          client: { kind: 'desktop', version: this.opts.clientVersion },
          ...(credential === undefined ? {} : { credential }),
          mode: 'control',
        }),
      );
    });
    socket.on('data', (chunk: Buffer) => {
      let messages: unknown[];
      try {
        messages = this.decoder.push(new Uint8Array(chunk));
      } catch {
        // The stream can't be resynchronised after a bad frame (codec.ts).
        socket.destroy();
        return;
      }
      for (const m of messages) this.receive(m);
    });
    socket.on('error', () => {
      // 'close' follows and handles the retry.
    });
    socket.on('close', () => {
      if (this.socket !== socket) return;
      this.socket = null;
      this.handshaken = false;
      for (const resolve of this.pending.values())
        resolve(unavailable('connection to the daemon closed'));
      this.pending.clear();
      for (const s of this.subs.values()) s.wireId = null;
      this.scheduleRetry();
    });
  }

  private scheduleRetry(slow = false): void {
    if (this.stopped) return;
    this.attempt += 1;
    const wait = slow ? 30_000 : this.backoff(this.attempt);
    if (this.current.state !== 'version_mismatch') {
      this.setStatus(this.disconnected(wait));
    }
    this.retryTimer = setTimeout(() => {
      this.retryTimer = null;
      this.open();
    }, wait);
  }

  private receive(raw: unknown): void {
    const parsed = ServerFrameSchema.safeParse(raw);
    if (!parsed.success) return; // A frame we don't understand: ignore rather than crash main.
    const f = parsed.data;
    switch (f.t) {
      case 'welcome':
        this.handshaken = true;
        this.attempt = 0;
        this.hint = undefined;
        this.setStatus({ state: 'connected', actor: f.actor, daemonEpoch: f.daemonEpoch });
        for (const s of this.subs.values()) this.sendSub(s);
        return;
      case 'reject':
        this.onReject(f.error);
        return;
      case 'res': {
        const resolve = this.pending.get(f.id);
        if (resolve === undefined) return; // A sub's acknowledgement, or a late answer.
        this.pending.delete(f.id);
        resolve(f.ok ? { ok: true, result: f.result } : { ok: false, error: f.error });
        return;
      }
      case 'evt':
        for (const s of this.subs.values()) {
          if (s.wireId !== f.sub) continue;
          s.lastSeq = f.event.seq;
          s.onEvent(f.event);
        }
        return;
      case 'lagged':
        for (const s of this.subs.values()) {
          if (s.wireId !== f.sub) continue;
          s.lastSeq = f.lastSeq;
          this.sendSub(s);
        }
        return;
    }
  }

  private onReject(error: ErrorBody): void {
    const socket = this.socket;
    this.socket = null;
    if (error.code === 'version_mismatch') {
      const data = error.data;
      const daemonBuild =
        typeof data === 'object' && data !== null && 'buildHash' in data
          ? String(data.buildHash)
          : 'unknown';
      this.setStatus({ state: 'version_mismatch', daemonBuild, clientBuild: this.opts.buildHash });
      socket?.destroy();
      // A mismatch lasts until one side is upgraded: retry slowly.
      this.scheduleRetry(true);
      return;
    }
    socket?.destroy();
    this.scheduleRetry();
  }

  private sendSub(sub: LocalSub): void {
    const id = this.nextId++;
    sub.wireId = id;
    this.socket?.write(
      encodeFrame({
        t: 'sub',
        id,
        topics: sub.topics,
        ...(sub.lastSeq === undefined ? {} : { sinceSeq: sub.lastSeq }),
      }),
    );
  }

  private setStatus(s: TransportStatus): void {
    this.current = s;
    for (const l of this.listeners) l(s);
  }
}
