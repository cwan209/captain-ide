import {
  CaptainError,
  EventSchema,
  FrameDecoder,
  METHODS,
  PROTOCOL_VERSION,
  ServerFrameSchema,
  TerminalFrameDecoder,
  decodeSnapshot,
  encodeFrame,
  encodeResize,
  encodeTerminalFrame,
  type CallOptions,
  type ConfirmRequest,
  type ErrorBody,
  type Event,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  type TerminalChannel,
  type Transport,
  type TransportStatus,
} from '@captain/protocol';

/**
 * The browser shell's Transport (§9.4): the socket protocol's frames over a WebSocket to the
 * daemon that served this page. The session cookie and the session's WebSocket token (offered as a
 * subprotocol) authenticate the handshake, so hello carries no credential. One control socket; one
 * more per open terminal, as over the Unix socket.
 */
export interface WebSocketTransportOptions {
  /** ws://host/ws of the page's own origin. */
  url: string;
  buildHash: string;
  /** The session's WebSocket token, read at every connect; null: not signed in on this origin. */
  token: () => string | null;
  /** Tests: replaces the daemon's confirm page. */
  confirm?: Transport['confirm'];
  backoffMs?: (attempt: number) => number;
  /** Tests: a WebSocket constructor. */
  WebSocketImpl?: typeof WebSocket;
  /** How long a call made before the handshake waits for it (default 10 s). */
  connectWaitMs?: number;
}

interface LocalSub {
  topics: readonly string[];
  onEvent: (e: Event) => void;
  lastSeq: number | undefined;
  wireId: number | null;
}

type Pending = (r: { ok: true; result: unknown } | { ok: false; error: ErrorBody }) => void;

const defaultBackoff = (n: number) => Math.min(10_000, 250 * 2 ** Math.min(n - 1, 6));
const enc = new TextEncoder();
const dec = new TextDecoder();
/** WebSocket.send takes ArrayBuffer-backed views only; protocol encoders return ArrayBufferLike. */
const wire = (u: Uint8Array): Uint8Array<ArrayBuffer> => new Uint8Array(u);

const WS_PROTOCOL = 'captain.v1';
const TOKEN_KEY = 'captain-ws-token';
const NOT_SIGNED_IN = 'not signed in: run `capi open` in a terminal';

/**
 * The WebSocket token (§22.6). The session cookie reaches every server on this host, whatever its
 * port, so the daemon also wants a token that only its own origin has seen: the login redirect
 * puts it in the fragment, which no server receives. Kept in this origin's storage, out of the
 * address bar and history.
 */
export function adoptWsToken(
  loc: Pick<Location, 'hash' | 'pathname' | 'search'>,
  storage: Pick<Storage, 'getItem' | 'setItem'>,
  replaceUrl: (url: string) => void,
): string | null {
  const fresh = new URLSearchParams(loc.hash.slice(1)).get(TOKEN_KEY);
  if (fresh !== null && fresh !== '') {
    storage.setItem(TOKEN_KEY, fresh);
    replaceUrl(loc.pathname + loc.search);
  }
  return storage.getItem(TOKEN_KEY);
}

const protocols = (token: string) => [WS_PROTOCOL, `captain-token.${token}`];

const CONFIRM_POLL_MS = 600;
const CONFIRM_WAIT_MS = 125_000;

/**
 * High-risk confirmation in the browser (§22.6): the daemon renders the question on a second
 * origin, which this page (and any script injected into it) can neither read, frame nor click.
 * The daemon then allows exactly that call, once.
 */
async function confirmOnPage(t: Transport, req: ConfirmRequest): Promise<boolean> {
  if (req.method === undefined) return false;
  // Open the tab inside the click: after an await the popup blocker would refuse it.
  const tab = window.open('about:blank', '_blank');
  if (tab === null) return false;
  try {
    const { id, url } = await t.call('web.confirmStart', {
      method: req.method,
      params: req.params ?? {},
      title: req.title,
      body: req.body,
      action: req.action,
      host: location.hostname === 'localhost' ? 'localhost' : '127.0.0.1',
    });
    tab.location.href = url;
    const deadline = Date.now() + CONFIRM_WAIT_MS;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, CONFIRM_POLL_MS));
      const { state } = await t.call('web.confirmStatus', { id });
      if (state !== 'pending') return state === 'confirmed';
    }
    return false;
  } catch {
    tab.close();
    return false;
  }
}

export function createWebSocketTransport(opts: WebSocketTransportOptions): Transport {
  const WS = opts.WebSocketImpl ?? WebSocket;
  const backoff = opts.backoffMs ?? defaultBackoff;
  const listeners = new Set<(s: TransportStatus) => void>();
  const pending = new Map<number, Pending>();
  const subs = new Map<number, LocalSub>();
  let status: TransportStatus = { state: 'connecting' };
  let socket: WebSocket | null = null;
  let handshaken = false;
  let nextId = 1;
  let nextLocal = 1;
  let attempt = 0;
  /**
   * Calls made before the handshake. A page's first queries go out while the socket is still
   * connecting; failing them showed "not connected to the daemon" on a healthy first load, and
   * nothing retried them. They wait for the welcome, or fail after connectWaitMs.
   */
  const waiting = new Set<{ send: () => void; fail: (message: string) => void }>();
  const connectWait = opts.connectWaitMs ?? 10_000;
  const failWaiting = (message: string) => {
    for (const w of [...waiting]) w.fail(message);
  };

  const setStatus = (s: TransportStatus) => {
    status = s;
    for (const l of listeners) l(s);
  };
  const sendFrame = (frame: unknown) => {
    if (socket?.readyState === WS.OPEN) socket.send(wire(encodeFrame(frame)));
  };
  const sendSub = (sub: LocalSub) => {
    const id = nextId++;
    sub.wireId = id;
    sendFrame({
      t: 'sub',
      id,
      topics: sub.topics,
      ...(sub.lastSeq === undefined ? {} : { sinceSeq: sub.lastSeq }),
    });
  };

  const receive = (raw: unknown) => {
    const parsed = ServerFrameSchema.safeParse(raw);
    if (!parsed.success) return;
    const f = parsed.data;
    switch (f.t) {
      case 'welcome':
        handshaken = true;
        attempt = 0;
        if (f.buildHash !== opts.buildHash && opts.buildHash !== 'dev') {
          // The daemon was upgraded under this page: reload for the matching UI (§7.7).
          setStatus({
            state: 'version_mismatch',
            daemonBuild: f.buildHash,
            clientBuild: opts.buildHash,
          });
          location.reload();
          return;
        }
        setStatus({ state: 'connected', actor: f.actor, daemonEpoch: f.daemonEpoch });
        for (const s of subs.values()) sendSub(s);
        for (const w of [...waiting]) w.send();
        return;
      case 'reject':
        socket?.close();
        return;
      case 'res': {
        const resolve = pending.get(f.id);
        if (resolve === undefined) return;
        pending.delete(f.id);
        resolve(f.ok ? { ok: true, result: f.result } : { ok: false, error: f.error });
        return;
      }
      case 'evt':
        for (const s of subs.values()) {
          if (s.wireId !== f.sub) continue;
          s.lastSeq = f.event.seq;
          const e = EventSchema.safeParse(f.event);
          if (e.success) s.onEvent(e.data);
        }
        return;
      case 'lagged':
        for (const s of subs.values()) {
          if (s.wireId !== f.sub) continue;
          s.lastSeq = f.lastSeq;
          sendSub(s);
        }
        return;
    }
  };

  const open = () => {
    setStatus({ state: 'connecting' });
    handshaken = false;
    const token = opts.token();
    if (token === null) {
      // Fail closed: without the token the daemon refuses the socket, so retrying cannot help.
      failWaiting(NOT_SIGNED_IN);
      setStatus({ state: 'disconnected', retryInMs: 0 });
      return;
    }
    const decoder = new FrameDecoder();
    const ws = new WS(opts.url, protocols(token));
    ws.binaryType = 'arraybuffer';
    socket = ws;
    ws.onopen = () => {
      ws.send(
        wire(
          encodeFrame({
            t: 'hello',
            protocol: PROTOCOL_VERSION,
            buildHash: opts.buildHash,
            client: { kind: 'browser', version: opts.buildHash },
            mode: 'control',
          }),
        ),
      );
    };
    ws.onmessage = (m: MessageEvent<unknown>) => {
      if (!(m.data instanceof ArrayBuffer)) return;
      let messages: unknown[];
      try {
        messages = decoder.push(new Uint8Array(m.data));
      } catch {
        ws.close();
        return;
      }
      for (const msg of messages) receive(msg);
    };
    ws.onclose = (e: CloseEvent) => {
      if (socket !== ws) return;
      socket = null;
      handshaken = false;
      for (const resolve of pending.values()) {
        resolve({
          ok: false,
          error: { code: 'daemon_unavailable', message: 'connection to the daemon closed' },
        });
      }
      pending.clear();
      for (const s of subs.values()) s.wireId = null;
      // 4401: signed out (`capi web logout`); 1008/401 at handshake surface as 1006.
      if (e.code === 4401) {
        // Signed out: no reconnect will come, so nothing that waits for one should keep waiting.
        failWaiting('signed out of Captain');
        setStatus({ state: 'disconnected', retryInMs: 0 });
        return;
      }
      attempt += 1;
      const wait = backoff(attempt);
      setStatus({ state: 'disconnected', retryInMs: wait });
      setTimeout(open, wait);
    };
  };
  open();

  const call = (method: string, params: unknown, callOpts?: CallOptions) =>
    new Promise<{ ok: true; result: unknown } | { ok: false; error: ErrorBody }>((resolve) => {
      const send = () => {
        const id = nextId++;
        pending.set(id, resolve);
        sendFrame({
          t: 'req',
          id,
          method,
          params,
          ...(callOpts === undefined ? {} : { opts: callOpts }),
        });
      };
      if (handshaken) {
        send();
        return;
      }
      if (status.state === 'disconnected' && status.retryInMs === 0) {
        resolve({
          ok: false,
          error: { code: 'daemon_unavailable', message: 'not connected to the daemon' },
        });
        return;
      }
      const entry = {
        send: () => {
          clearTimeout(timer);
          waiting.delete(entry);
          send();
        },
        fail: (message: string) => {
          clearTimeout(timer);
          waiting.delete(entry);
          resolve({ ok: false, error: { code: 'daemon_unavailable', message } });
        },
      };
      const timer = setTimeout(() => {
        entry.fail('not connected to the daemon');
      }, connectWait);
      waiting.add(entry);
    });

  const transport: Transport = {
    async call<M extends MethodName>(method: M, params: ParamsOf<M>, callOpts?: CallOptions) {
      const res = await call(method, params, callOpts);
      if (!res.ok) throw CaptainError.fromBody(res.error);
      const parsed = METHODS[method].result.safeParse(res.result);
      if (!parsed.success) {
        throw new CaptainError('internal', `daemon sent an invalid ${method} result`);
      }
      return parsed.data as ResultOf<M>;
    },

    subscribe(topics, onEvent, subOpts) {
      const local = nextLocal++;
      const sub: LocalSub = { topics, onEvent, lastSeq: subOpts?.sinceSeq, wireId: null };
      subs.set(local, sub);
      if (handshaken) sendSub(sub);
      return {
        close: () => {
          subs.delete(local);
          if (sub.wireId !== null) sendFrame({ t: 'unsub', id: sub.wireId });
        },
      };
    },

    openTerminal: (runId, size) => Promise.resolve(openTerminal(WS, opts, runId, size)),

    confirm: (req) =>
      opts.confirm === undefined ? confirmOnPage(transport, req) : opts.confirm(req),

    onStatus(listener) {
      listeners.add(listener);
      listener(status);
      return () => listeners.delete(listener);
    },
  };
  return transport;
}

/** One terminal: its own WebSocket, hello in terminal mode, then binary frames (§9.1). */
function openTerminal(
  WS: typeof WebSocket,
  opts: WebSocketTransportOptions,
  runId: string,
  initial: { cols: number; rows: number },
): TerminalChannel {
  const snap = new Set<(d: Uint8Array) => void>();
  const out = new Set<(d: Uint8Array) => void>();
  const lag = new Set<() => void>();
  const end = new Set<(i: { state: string; exitCode: number | null }) => void>();
  let size = initial;
  let closed = false;
  let ws: WebSocket | null = null;

  const attach = () => {
    if (closed) return;
    const token = opts.token();
    if (token === null) {
      for (const l of end) l({ state: `error: ${NOT_SIGNED_IN}`, exitCode: null });
      return;
    }
    const sock = new WS(opts.url, protocols(token));
    sock.binaryType = 'arraybuffer';
    ws = sock;
    // The welcome is a length-prefixed JSON frame; binary terminal frames follow it.
    let pre: Uint8Array | null = new Uint8Array(0);
    const frames = new TerminalFrameDecoder();
    sock.onopen = () => {
      sock.send(
        wire(
          encodeFrame({
            t: 'hello',
            protocol: PROTOCOL_VERSION,
            buildHash: opts.buildHash,
            client: { kind: 'browser', version: opts.buildHash },
            mode: 'terminal',
          }),
        ),
      );
      sock.send(wire(encodeFrame({ t: 'attach', runId, ...size })));
    };
    sock.onmessage = (m: MessageEvent<unknown>) => {
      if (!(m.data instanceof ArrayBuffer)) return;
      let bytes = new Uint8Array(m.data);
      if (pre !== null) {
        const joined = new Uint8Array(pre.length + bytes.length);
        joined.set(pre);
        joined.set(bytes, pre.length);
        if (joined.length < 4) {
          pre = joined;
          return;
        }
        const len = new DataView(joined.buffer).getUint32(0, false);
        if (joined.length < 4 + len) {
          pre = joined;
          return;
        }
        const first: unknown = JSON.parse(dec.decode(joined.subarray(4, 4 + len)));
        pre = null;
        if (
          typeof first !== 'object' ||
          first === null ||
          !('t' in first) ||
          first.t !== 'welcome'
        ) {
          for (const l of end)
            l({ state: 'error: the daemon refused the terminal', exitCode: null });
          sock.close();
          return;
        }
        bytes = joined.slice(4 + len);
      }
      for (const f of frames.push(bytes)) {
        switch (f.type) {
          case 'snapshot': {
            const data = enc.encode(decodeSnapshot(f.payload).data);
            for (const l of snap) l(data);
            break;
          }
          case 'output':
            for (const l of out) l(f.payload);
            break;
          case 'lagged':
            for (const l of lag) l();
            sock.close();
            if (ws === sock) attach();
            return;
          case 'ended': {
            const info = parseEnded(f.payload);
            for (const l of end) l(info);
            break;
          }
          case 'detach':
          case 'input':
          case 'resize':
          case 'credit':
            break;
        }
      }
    };
  };
  attach();

  const add =
    <T>(set: Set<T>) =>
    (l: T) => {
      set.add(l);
      return () => {
        set.delete(l);
      };
    };
  return {
    onSnapshot: add(snap),
    onOutput: add(out),
    onLagged: add(lag),
    onEnded: add(end),
    write: (d) => {
      if (ws?.readyState === WS.OPEN)
        ws.send(wire(encodeTerminalFrame('input', typeof d === 'string' ? enc.encode(d) : d)));
    },
    resize: (s) => {
      size = s;
      if (ws?.readyState === WS.OPEN) ws.send(wire(encodeResize(s.cols, s.rows)));
    },
    close: () => {
      closed = true;
      if (ws?.readyState === WS.OPEN) ws.send(wire(encodeTerminalFrame('detach')));
      ws?.close();
      ws = null;
    },
  };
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
