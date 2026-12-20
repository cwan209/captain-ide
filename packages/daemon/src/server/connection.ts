import {
  AttachSchema,
  CaptainError,
  ClientFrameSchema,
  FrameDecoder,
  HelloSchema,
  PROTOCOL_VERSION,
  isCompatibleProtocol,
  TerminalFrameDecoder,
  encodeFrame,
  encodeSnapshot,
  encodeTerminalFrame,
  decodeResize,
  type ErrorBody,
  type Event,
  type Topic,
  type RunId,
  type ServerFrame,
} from '@captain/protocol';
import { errorFields, type Logger } from '../log.ts';
import type { RunsDomain } from '../domains/runs/index.ts';
import type { Dispatcher } from './dispatch.ts';
import { identify, type Caller, type IdentityDeps } from './identity.ts';

const HELLO_TIMEOUT_MS = 5000;
/** A terminal client this far behind is dropped and re-attaches for a fresh snapshot (§9.1). */
const MAX_TERMINAL_BACKLOG = 1024 * 1024;

export interface ConnectionDeps {
  dispatcher: Dispatcher;
  /** Event subscriptions (§9.1): replay from the events table, then live batches. */
  events: {
    read(since: number): readonly Event[];
    onCommitted(fn: (events: readonly Event[]) => void): () => void;
  };
  identity: IdentityDeps;
  terminal: RunsDomain['terminal'];
  buildHash: string;
  daemonEpoch: () => number;
  log: Logger;
}

/**
 * The byte stream a connection runs on: a Unix socket (net.Socket fits as is) or a WebSocket from
 * the browser shell (server/web), which carries the same frames (§9.4).
 */
export interface FrameStream {
  write(bytes: Uint8Array): unknown;
  // Two overloads, not one optional parameter: net.Socket must stay assignable, and none of its
  // end() overloads takes `Uint8Array | undefined`.
  end(): unknown;
  // eslint-disable-next-line @typescript-eslint/unified-signatures
  end(bytes: Uint8Array): unknown;
  destroy(): unknown;
  readonly destroyed: boolean;
  /** Bytes queued but not yet sent: the backpressure signal for slow clients. */
  readonly writableLength: number;
  on(event: 'data', listener: (chunk: Buffer) => void): unknown;
  on(event: 'error', listener: (err: Error) => void): unknown;
  on(event: 'close', listener: () => void): unknown;
}

export interface ConnectionOptions {
  /**
   * Already authenticated by the transport: the browser shell's session cookie (§22.6). The hello's
   * credential is then ignored; the protocol version is still checked.
   */
  preauthenticated?: Caller;
  /**
   * Destructive calls from a browser page: `confirmed` is the page's word, which an XSS controls,
   * so it counts only if the person confirmed this method on the daemon's confirm page (§22.6).
   */
  confirmGrant?: (method: string, params: unknown) => boolean;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * One client connection: hello/welcome, then either control frames (req/res) or a terminal stream.
 * Decoding is one frame at a time so a terminal connection can switch to binary framing right after
 * `attach` without losing the bytes that followed it in the same chunk.
 */
export function handleConnection(
  sock: FrameStream,
  deps: ConnectionDeps,
  opts: ConnectionOptions = {},
): void {
  const json = new FrameDecoder();
  let caller: Caller | null = null;
  let mode: 'hello' | 'control' | 'attach' | 'terminal' | 'closed' = 'hello';
  let terminal: TerminalFrameDecoder | null = null;
  let detach: (() => void) | null = null;
  let runIdForInput: RunId | null = null;
  let sinkForSize: Parameters<RunsDomain['terminal']['attach']>[1] | undefined;
  let chain = Promise.resolve();
  // Aborts handlers still waiting for this caller, such as a permission hook Claude has killed.
  const closed = new AbortController();
  const subs = new Map<number, () => void>();

  /**
   * Replay what the client missed, then forward live batches. Live events that arrive during the
   * replay are skipped by seq, so nothing is sent twice. A client too far behind gets `lagged`
   * and resubscribes from lastSeq.
   */
  const subscribe = (
    id: number,
    topics: readonly Topic[],
    sinceSeq: number | null,
  ): (() => void) => {
    const wants = (e: Event) =>
      topics.some((t) => {
        const [entity, entityId] = t.split(':');
        return e.entity === entity && (entityId === undefined || e.entityId === entityId);
      });
    let lastSent = sinceSeq ?? Number.MAX_SAFE_INTEGER;
    // An object, not a `let`: forward() flips it from inside a callback, which narrowing can't see.
    const state = { closed: false };
    const forward = (events: readonly Event[]) => {
      for (const event of events) {
        if (state.closed) return;
        if (event.seq <= lastSent && sinceSeq !== null) continue;
        lastSent = event.seq;
        if (!wants(event)) continue;
        if (sock.writableLength > MAX_TERMINAL_BACKLOG) {
          send({ t: 'lagged', sub: id, lastSeq: event.seq - 1 });
          state.closed = true;
          off();
          subs.delete(id);
          return;
        }
        send({ t: 'evt', sub: id, event });
      }
    };
    const off = deps.events.onCommitted(forward);
    if (sinceSeq !== null) {
      // Page through the backlog; each page is at most 1000 events.
      while (!state.closed) {
        const page = deps.events.read(lastSent);
        if (page.length === 0) break;
        forward(page);
      }
    } else {
      lastSent = 0;
    }
    return () => {
      state.closed = true;
      off();
    };
  };

  const send = (frame: ServerFrame) => {
    if (!sock.destroyed) sock.write(encodeFrame(frame));
  };
  const fail = (error: ErrorBody) => {
    send({ t: 'reject', error });
    mode = 'closed';
    sock.end();
  };

  const helloTimer = setTimeout(() => {
    if (mode === 'hello') fail({ code: 'usage', message: 'no hello within 5 s' });
  }, HELLO_TIMEOUT_MS);
  helloTimer.unref();

  const onJson = (msg: unknown): void => {
    if (mode === 'hello') {
      clearTimeout(helloTimer);
      const hello = HelloSchema.safeParse(msg);
      if (!hello.success) {
        fail({ code: 'usage', message: 'first frame must be hello' });
        return;
      }
      if (!isCompatibleProtocol(PROTOCOL_VERSION, hello.data.protocol)) {
        // Same major is enough: within it the protocol only adds (§7.7, docs/PROTOCOL.md).
        fail({
          code: 'version_mismatch',
          message: `daemon speaks protocol ${PROTOCOL_VERSION}, client ${hello.data.protocol}`,
          hint: 'restart the daemon or use the capi CLI installed with it',
          data: { daemon: PROTOCOL_VERSION, client: hello.data.protocol },
        });
        return;
      }
      try {
        caller = opts.preauthenticated ?? identify(hello.data.credential, deps.identity);
      } catch (err) {
        fail(
          err instanceof CaptainError
            ? err.toBody()
            : { code: 'forbidden', message: 'bad credential' },
        );
        return;
      }
      // A differing buildHash is reported, not refused: the client decides (drain-upgrade prompt).
      send({
        t: 'welcome',
        protocol: PROTOCOL_VERSION,
        buildHash: deps.buildHash,
        actor: caller.actor,
        daemonEpoch: deps.daemonEpoch(),
      });
      mode = hello.data.mode === 'terminal' ? 'attach' : 'control';
      return;
    }
    if (mode === 'attach') {
      const attach = AttachSchema.safeParse(msg);
      if (!attach.success) {
        fail({ code: 'usage', message: 'terminal connections must attach first' });
        return;
      }
      const { runId, cols, rows } = attach.data;
      const sink = {
        output: (data: string) => {
          if (sock.writableLength > MAX_TERMINAL_BACKLOG) {
            sock.write(encodeTerminalFrame('lagged'));
            detach?.();
            sock.end();
            return;
          }
          sock.write(encodeTerminalFrame('output', encoder.encode(data)));
        },
        ended: (info: { exitCode: number | null; stoppedByUs: boolean }) => {
          const state = info.stoppedByUs ? 'killed' : 'exited';
          sock.end(
            encodeTerminalFrame(
              'ended',
              encoder.encode(JSON.stringify({ state, exitCode: info.exitCode })),
            ),
          );
        },
      };
      const attached = deps.terminal.attach(runId, sink);
      if (attached === null) {
        fail({ code: 'not_found', message: `run ${runId} has no live terminal` });
        return;
      }
      detach = () => {
        attached.detach();
      };
      runIdForInput = runId;
      sinkForSize = sink;
      mode = 'terminal';
      // The snapshot carries its size; the client resizes to it before writing (§7.4).
      sock.write(encodeTerminalFrame('snapshot', encodeSnapshot(attached.snapshot)));
      if (attached.pending !== '')
        sock.write(encodeTerminalFrame('output', encoder.encode(attached.pending)));
      // The pty takes the smallest size among attached clients (tmux's default).
      deps.terminal.resize(runId, cols, rows, sink);
      terminal = new TerminalFrameDecoder();
      const rest = json.takeRest();
      if (rest.length > 0) onTerminalBytes(rest);
      return;
    }
    const frame = ClientFrameSchema.safeParse(msg);
    if (!frame.success || caller === null) {
      fail({ code: 'usage', message: 'malformed frame' });
      return;
    }
    const f = frame.data;
    switch (f.t) {
      case 'req': {
        const who = caller;
        let callOpts = f.opts;
        if (opts.confirmGrant !== undefined && callOpts?.confirmed === true) {
          if (!opts.confirmGrant(f.method, f.params)) {
            const rest = { ...callOpts };
            delete rest.confirmed;
            callOpts = rest;
          }
        }
        // Requests on one connection answer in order; callers rely on it for read-your-writes.
        chain = chain.then(async () => {
          const res = await deps.dispatcher.dispatch(
            who,
            f.method,
            f.params,
            callOpts,
            closed.signal,
          );
          send(
            res.ok
              ? { t: 'res', id: f.id, ok: true, result: res.result }
              : { t: 'res', id: f.id, ok: false, error: res.error },
          );
        });
        return;
      }
      case 'sub': {
        subs.get(f.id)?.();
        subs.set(f.id, subscribe(f.id, f.topics, f.sinceSeq ?? null));
        return;
      }
      case 'unsub':
        subs.get(f.id)?.();
        subs.delete(f.id);
        return;
      case 'hello':
      case 'attach': {
        fail({ code: 'usage', message: `unexpected ${f.t}` });
        return;
      }
    }
  };

  const onTerminalBytes = (chunk: Uint8Array): void => {
    if (terminal === null || runIdForInput === null) return;
    for (const frame of terminal.push(chunk)) {
      switch (frame.type) {
        case 'input':
          // Dropped unless this run is taken over (§6.2); take-over is a method, not a frame.
          deps.terminal.input(runIdForInput, decoder.decode(frame.payload));
          break;
        case 'resize': {
          const { cols, rows } = decodeResize(frame.payload);
          deps.terminal.resize(runIdForInput, cols, rows, sinkForSize);
          break;
        }
        case 'detach':
          detach?.();
          sock.end();
          break;
        case 'snapshot':
        case 'output':
        case 'lagged':
        case 'ended':
        case 'credit':
          break;
      }
    }
  };

  sock.on('data', (chunk: Buffer) => {
    try {
      if (mode === 'terminal') {
        onTerminalBytes(chunk);
        return;
      }
      json.feed(chunk);
      // onJson may switch the mode; after the switch the remaining bytes are not JSON frames.
      const current = (): typeof mode => mode;
      while (current() !== 'closed' && current() !== 'terminal') {
        const msg = json.next();
        if (msg === undefined) break;
        onJson(msg);
      }
    } catch (err) {
      deps.log.warn('connection protocol error', errorFields(err));
      if (err instanceof CaptainError) fail(err.toBody());
      else sock.destroy();
    }
  });
  sock.on('error', () => undefined);
  sock.on('close', () => {
    closed.abort();
    clearTimeout(helloTimer);
    for (const off of subs.values()) off();
    subs.clear();
    detach?.();
  });
}
