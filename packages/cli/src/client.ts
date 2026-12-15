import { connect as netConnect, type Socket } from 'node:net';
import {
  CaptainError,
  type CallOptions,
  type Credential,
  encodeFrame,
  ErrorBodySchema,
  FrameDecoder,
  PROTOCOL_VERSION,
  ServerFrameSchema,
} from '@captain/protocol';

export interface ClientOptions {
  socketPath: string;
  buildHash: string;
  clientVersion: string;
  credential?: Credential | undefined;
  /** Give up connecting/handshaking after this long; the daemon answers hello in microseconds. */
  connectTimeoutMs?: number;
}

export interface Connection {
  readonly actor: string;
  call(method: string, params: unknown, opts?: CallOptions): Promise<unknown>;
  close(): void;
}

const UNAVAILABLE_HINT =
  'start it with `capi daemon start` (or check CAPTAIN_HOME); agents should report this and stop';

/** A control connection to captaind (§9.1): hello/welcome, then req/res frames. */
export async function connect(opts: ClientOptions): Promise<Connection> {
  const socket = await open(opts.socketPath, opts.connectTimeoutMs ?? 2000);
  const decoder = new FrameDecoder();
  const pending = new Map<
    number,
    { resolve: (v: unknown) => void; reject: (e: unknown) => void }
  >();
  let nextId = 1;
  let closedError: CaptainError | null = null;
  let onWelcome: ((actor: string) => void) | null = null;
  let onHandshakeError: ((e: CaptainError) => void) | null = null;

  const fail = (e: CaptainError): void => {
    closedError ??= e;
    onHandshakeError?.(e);
    for (const p of pending.values()) p.reject(e);
    pending.clear();
  };

  socket.on('data', (chunk: Buffer) => {
    let frames: unknown[];
    try {
      frames = decoder.push(new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength));
    } catch (e) {
      fail(e instanceof CaptainError ? e : new CaptainError('internal', 'bad frame from daemon'));
      socket.destroy();
      return;
    }
    for (const raw of frames) {
      const parsed = ServerFrameSchema.safeParse(raw);
      if (!parsed.success) {
        fail(new CaptainError('internal', 'daemon sent a frame this capi CLI does not understand'));
        socket.destroy();
        return;
      }
      const f = parsed.data;
      switch (f.t) {
        case 'welcome':
          onWelcome?.(f.actor);
          break;
        case 'reject':
          fail(CaptainError.fromBody(f.error));
          socket.destroy();
          break;
        case 'res': {
          const p = pending.get(f.id);
          if (!p) break;
          pending.delete(f.id);
          if (f.ok) p.resolve(f.result);
          else p.reject(CaptainError.fromBody(ErrorBodySchema.parse(f.error)));
          break;
        }
        case 'evt':
        case 'lagged':
          // The CLI does not subscribe; `capi wait` waits on the daemon side.
          break;
      }
    }
  });
  socket.on('error', () => {
    fail(
      new CaptainError('daemon_unavailable', 'lost the connection to captaind', UNAVAILABLE_HINT),
    );
  });
  socket.on('close', () => {
    fail(
      new CaptainError('daemon_unavailable', 'captaind closed the connection', UNAVAILABLE_HINT),
    );
  });

  const actor = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(
        new CaptainError(
          'daemon_unavailable',
          'captaind did not answer the handshake',
          UNAVAILABLE_HINT,
        ),
      );
      socket.destroy();
    }, opts.connectTimeoutMs ?? 2000);
    onWelcome = (a) => {
      clearTimeout(timer);
      resolve(a);
    };
    onHandshakeError = (e) => {
      clearTimeout(timer);
      reject(e);
    };
    socket.write(
      encodeFrame({
        t: 'hello',
        protocol: PROTOCOL_VERSION,
        buildHash: opts.buildHash,
        client: { kind: 'cli', version: opts.clientVersion },
        ...(opts.credential ? { credential: opts.credential } : {}),
        mode: 'control',
      }),
    );
  });
  onHandshakeError = null;

  return {
    actor,
    call(method, params, callOpts) {
      if (closedError) return Promise.reject(closedError);
      const id = nextId++;
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject });
        socket.write(
          encodeFrame({
            t: 'req',
            id,
            method,
            params,
            ...(callOpts && Object.keys(callOpts).length > 0 ? { opts: callOpts } : {}),
          }),
        );
      });
    },
    close() {
      socket.end();
    },
  };
}

function open(path: string, timeoutMs: number): Promise<Socket> {
  return new Promise((resolve, reject) => {
    const socket = netConnect(path);
    const timer = setTimeout(() => {
      socket.destroy();
      reject(
        new CaptainError(
          'daemon_unavailable',
          `captaind did not accept a connection at ${path}`,
          UNAVAILABLE_HINT,
        ),
      );
    }, timeoutMs);
    socket.once('connect', () => {
      clearTimeout(timer);
      resolve(socket);
    });
    socket.once('error', (err: NodeJS.ErrnoException) => {
      clearTimeout(timer);
      reject(
        new CaptainError(
          'daemon_unavailable',
          `captaind is not running (${err.code ?? 'error'} at ${path})`,
          UNAVAILABLE_HINT,
        ),
      );
    });
  });
}
