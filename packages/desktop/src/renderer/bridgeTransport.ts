import {
  CaptainError,
  EventSchema,
  METHODS,
  type MethodName,
  type ParamsOf,
  type ResultOf,
  type TerminalChannel,
  type Transport,
  type TransportStatus,
} from '@captain/protocol';
import type { CaptainBridge, TerminalHandle } from '../shared/bridge.ts';

/**
 * The ui's Transport over Electron's preload bridge. Results are parsed with the method table's
 * zod schemas here: what comes back from main is external data (CLAUDE.md), and parsing restores
 * zod output types and CaptainError, which can't cross contextBridge.
 */
export function createBridgeTransport(bridge: CaptainBridge): Transport {
  return {
    async call<M extends MethodName>(method: M, params: ParamsOf<M>, opts?: object) {
      const res = await bridge.call(method, params, opts);
      if (!res.ok) throw CaptainError.fromBody(res.error);
      const parsed = METHODS[method].result.safeParse(res.result);
      if (!parsed.success) {
        throw new CaptainError(
          'internal',
          `daemon sent an invalid ${method} result`,
          undefined,
          parsed.error.issues,
        );
      }
      return parsed.data as ResultOf<M>;
    },

    subscribe(topics, onEvent, opts) {
      let id: string | null = null;
      let closed = false;
      const deliver = (raw: unknown) => {
        const e = EventSchema.safeParse(raw);
        if (e.success) onEvent(e.data);
      };
      bridge.subscribe(topics, opts?.sinceSeq, deliver).then(
        (got) => {
          if (closed) bridge.unsubscribe(got);
          else id = got;
        },
        () => undefined, // refused: the UI still works by refetching on reconnect
      );
      return {
        close: () => {
          closed = true;
          if (id !== null) bridge.unsubscribe(id);
        },
      };
    },

    async openTerminal(runId, size) {
      const snap = new Set<(d: Uint8Array) => void>();
      const out = new Set<(d: Uint8Array) => void>();
      const lag = new Set<() => void>();
      const end = new Set<(i: { state: string; exitCode: number | null }) => void>();
      const handle: TerminalHandle = await bridge.openTerminal(runId, size.cols, size.rows, {
        onSnapshot: (d) => {
          for (const l of snap) l(d);
        },
        onOutput: (d) => {
          for (const l of out) l(d);
        },
        onLagged: () => {
          for (const l of lag) l();
        },
        onEnded: (i) => {
          for (const l of end) l(i);
        },
      });
      const add =
        <T>(set: Set<T>) =>
        (l: T) => {
          set.add(l);
          return () => {
            set.delete(l);
          };
        };
      const channel: TerminalChannel = {
        onSnapshot: add(snap),
        onOutput: add(out),
        onLagged: add(lag),
        onEnded: add(end),
        write: (d) => {
          handle.write(d);
        },
        resize: (s) => {
          handle.resize(s.cols, s.rows);
        },
        close: () => {
          handle.close();
        },
      };
      return channel;
    },

    confirm: (req) => bridge.confirm(req),

    onStatus: (listener: (s: TransportStatus) => void) => bridge.onStatus(listener),
  };
}
