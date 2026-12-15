import type { Event, Topic } from './events.ts';
import type { RunId } from './ids.ts';
import type { MethodName, ParamsOf, ResultOf } from './methods/index.ts';
import type { CallOptions } from './wire/frames.ts';

/**
 * The only way the UI talks to the daemon (§9.4). Electron's preload implements it with IPC and
 * MessagePorts; the browser shell implements it with a WebSocket. The UI never knows which.
 */
export interface Transport {
  /** Call one method from the method table. Rejects with CaptainError. */
  call<M extends MethodName>(
    method: M,
    params: ParamsOf<M>,
    opts?: CallOptions,
  ): Promise<ResultOf<M>>;

  /** Live events for topics, after replaying from sinceSeq. Survives reconnects (resumes from last seq). */
  subscribe(
    topics: readonly Topic[],
    onEvent: (event: Event) => void,
    opts?: { sinceSeq?: number },
  ): Subscription;

  /** Open a run's terminal. Bytes bypass React and the event bus. */
  openTerminal(runId: RunId, size: TerminalSize): Promise<TerminalChannel>;

  /**
   * High-risk confirmation outside the page's control: a native dialog in Electron, a page on a
   * second origin in the browser (§20.6). Resolves true only if the person confirmed.
   */
  confirm(request: ConfirmRequest): Promise<boolean>;

  /** Connection state, for the "daemon unreachable / version differs" banner. */
  onStatus(listener: (status: TransportStatus) => void): () => void;
}

export interface Subscription {
  close(): void;
}

export interface TerminalSize {
  cols: number;
  rows: number;
}

export interface TerminalChannel {
  onSnapshot(listener: (data: Uint8Array) => void): () => void;
  onOutput(listener: (data: Uint8Array) => void): () => void;
  /** Frames were dropped; the channel re-attaches and a new snapshot follows. */
  onLagged(listener: () => void): () => void;
  onEnded(listener: (info: { state: string; exitCode: number | null }) => void): () => void;
  /** Keystrokes; the daemon accepts them only while this client has taken over the run. */
  write(data: string | Uint8Array): void;
  resize(size: TerminalSize): void;
  close(): void;
}

export interface ConfirmRequest {
  title: string;
  body: string;
  /** Label of the confirming button, e.g. "Delete 12 tasks". */
  action: string;
  method?: MethodName;
  /** The params the confirmed call will send. The browser's grant is bound to them. */
  params?: unknown;
}

export type TransportStatus =
  | { state: 'connecting' }
  | { state: 'connected'; actor: string; daemonEpoch: number }
  | {
      state: 'disconnected';
      retryInMs: number;
      /** What the client did or what the person can do about it, e.g. after trying to start captaind. */
      hint?: string;
    }
  | { state: 'version_mismatch'; daemonBuild: string; clientBuild: string };
