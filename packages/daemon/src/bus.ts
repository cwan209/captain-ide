import type { AgentEventEnvelope, Event, Run } from '@captain/protocol';

/**
 * In-process notifications between domains and to the server (§4.4). Reverse dependencies
 * (runs → orchestration, runs → clients) go through here instead of imports.
 */
export interface BusEvents {
  /** Events core committed, in seq order; client subscriptions stream these. */
  'core.events': readonly Event[];
  'run.changed': Run;
  /** A poll committed (with or without changes): stale Needs-you items about it can be retired. */
  'source.polled': { sourceId: string };
  'run.agent_event': AgentEventEnvelope;
  /** The run cannot proceed without a person (e.g. workspace trust). An ask is created as well. */
  'run.needs_user': {
    runId: Run['id'];
    kind: 'workspace_trust' | 'message_not_delivered';
    detail: string;
  };
}

type Listener<K extends keyof BusEvents> = (payload: BusEvents[K]) => void;

export class Bus {
  private readonly listeners = new Map<keyof BusEvents, Set<(payload: never) => void>>();

  on<K extends keyof BusEvents>(type: K, fn: Listener<K>): () => void {
    let set = this.listeners.get(type);
    if (set === undefined) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(fn);
    return () => set.delete(fn);
  }

  emit<K extends keyof BusEvents>(type: K, payload: BusEvents[K]): void {
    for (const fn of this.listeners.get(type) ?? []) {
      // One failing subscriber must not stop the others or the emitter.
      try {
        (fn as Listener<K>)(payload);
      } catch {
        /* subscribers log their own errors */
      }
    }
  }
}
