/**
 * The raw API preload exposes to the page as `window.captainBridge`. Only plain data and callbacks
 * cross contextBridge: errors become `{ ok: false, error }` values because Error subclasses lose
 * their fields on the way, and the renderer turns them back into CaptainError (bridgeTransport.ts).
 */
import type { ConfirmRequest, ErrorBody, TransportStatus } from '@captain/protocol';

export type WireResult = { ok: true; result: unknown } | { ok: false; error: ErrorBody };

export interface TerminalHandlers {
  onSnapshot: (data: Uint8Array) => void;
  onOutput: (data: Uint8Array) => void;
  onLagged: () => void;
  onEnded: (info: { state: string; exitCode: number | null }) => void;
}

export interface TerminalHandle {
  write: (data: string | Uint8Array) => void;
  resize: (cols: number, rows: number) => void;
  close: () => void;
}

export interface CaptainBridge {
  call: (method: string, params: unknown, opts: unknown) => Promise<WireResult>;
  subscribe: (
    topics: readonly string[],
    sinceSeq: number | undefined,
    onEvent: (event: unknown) => void,
  ) => Promise<string>;
  unsubscribe: (id: string) => void;
  openTerminal: (
    runId: string,
    cols: number,
    rows: number,
    handlers: TerminalHandlers,
  ) => Promise<TerminalHandle>;
  confirm: (req: ConfirmRequest) => Promise<boolean>;
  onStatus: (listener: (status: TransportStatus) => void) => () => void;
}

/** IPC channel names, one place so main and preload can't disagree. */
export const IPC = {
  call: 'captain:call',
  subscribe: 'captain:subscribe',
  unsubscribe: 'captain:unsubscribe',
  event: 'captain:event',
  terminalOpen: 'captain:terminal-open',
  terminalPort: 'captain:terminal-port',
  confirm: 'captain:confirm',
  status: 'captain:status',
  statusNow: 'captain:status-now',
} as const;

/** Messages on a terminal's MessagePort. Bytes travel as Uint8Array (structured clone). */
export type PortToPage =
  | { type: 'snapshot'; data: Uint8Array }
  | { type: 'output'; data: Uint8Array }
  | { type: 'lagged' }
  | { type: 'ended'; state: string; exitCode: number | null }
  | { type: 'error'; message: string };

export type PageToPort =
  | { type: 'input'; data: Uint8Array }
  | { type: 'resize'; cols: number; rows: number }
  | { type: 'close' };
