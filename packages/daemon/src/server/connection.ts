import type { Socket } from 'node:net';
import {
  AttachSchema,
  CaptainError,
  ClientFrameSchema,
  FrameDecoder,
  HelloSchema,
  PROTOCOL_VERSION,
  TerminalFrameDecoder,
  encodeFrame,
  encodeSnapshot,
  encodeTerminalFrame,
  decodeResize,
  type ErrorBody,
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
  identity: IdentityDeps;
  terminal: RunsDomain['terminal'];
  buildHash: string;
  daemonEpoch: () => number;
  log: Logger;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * One client connection: hello/welcome, then either control frames (req/res) or a terminal stream.
 * Decoding is one frame at a time so a terminal connection can switch to binary framing right after
 * `attach` without losing the bytes that followed it in the same chunk.
 */
export function handleConnection(sock: Socket, deps: ConnectionDeps): void {
  const json = new FrameDecoder();
  let caller: Caller | null = null;
  let mode: 'hello' | 'control' | 'attach' | 'terminal' | 'closed' = 'hello';
  let terminal: TerminalFrameDecoder | null = null;
  let detach: (() => void) | null = null;
  let runIdForInput: RunId | null = null;
  let chain = Promise.resolve();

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
      if (hello.data.protocol !== PROTOCOL_VERSION) {
        // No compatibility matrix: one person, one repo, one build (§7.7).
        fail({
          code: 'version_mismatch',
          message: `daemon speaks protocol ${PROTOCOL_VERSION}, client ${hello.data.protocol}`,
          hint: 'restart the daemon or use the cap installed with it',
          data: { daemon: PROTOCOL_VERSION, client: hello.data.protocol },
        });
        return;
      }
      try {
        caller = identify(hello.data.credential, deps.identity);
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
      mode = 'terminal';
      // The snapshot carries its size; the client resizes to it before writing (§7.4).
      sock.write(encodeTerminalFrame('snapshot', encodeSnapshot(attached.snapshot)));
      if (attached.pending !== '')
        sock.write(encodeTerminalFrame('output', encoder.encode(attached.pending)));
      // The size a client asks for wins: the pty follows the last client that attached or resized.
      deps.terminal.resize(runId, cols, rows);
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
        // Requests on one connection answer in order; callers rely on it for read-your-writes.
        chain = chain.then(async () => {
          const res = await deps.dispatcher.dispatch(who, f.method, f.params, f.opts);
          send(
            res.ok
              ? { t: 'res', id: f.id, ok: true, result: res.result }
              : { t: 'res', id: f.id, ok: false, error: res.error },
          );
        });
        return;
      }
      case 'sub':
      case 'unsub':
        // Event subscriptions replay from the events table, which arrives with core (line A).
        send({
          t: 'res',
          id: f.id,
          ok: false,
          error: { code: 'internal', message: 'event subscriptions are not implemented yet' },
        });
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
          deps.terminal.resize(runIdForInput, cols, rows);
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
    clearTimeout(helloTimer);
    detach?.();
  });
}
