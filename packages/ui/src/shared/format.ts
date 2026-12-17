import { shortId, type DisplayState, type Run, type RunState } from '@captain/protocol';

export { shortId };

/** Relative age for lists: "now", "5m", "3h", "2d". */
export function age(iso: string, now: Date = new Date()): string {
  const s = Math.max(0, (now.getTime() - Date.parse(iso)) / 1000);
  if (s < 45) return 'now';
  if (s < 3600) return `${Math.round(s / 60)}m`;
  if (s < 86_400) return `${Math.round(s / 3600)}h`;
  return `${Math.round(s / 86_400)}d`;
}

/** Local wall-clock time; timestamps on the wire are UTC (common.ts). */
export function clock(iso: string): string {
  return new Date(iso).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

export function cost(run: Pick<Run, 'costUsd' | 'costIsEstimate'>): string {
  if (run.costUsd === null) return '—';
  // Haiku runs cost cents or less: two decimals would show most of them as $0.00.
  const usd =
    run.costUsd >= 0.1 || run.costUsd === 0 ? run.costUsd.toFixed(2) : run.costUsd.toFixed(3);
  return `${run.costIsEstimate ? '~' : ''}$${usd}`;
}

export function tokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1000) return `${Math.round(n / 1000)}k`;
  return String(n);
}

export const LIVE_RUN_STATES: ReadonlySet<RunState> = new Set([
  'queued',
  'starting',
  'working',
  'idle',
  'waiting_permission',
  'stuck',
]);

export const isLive = (run: Pick<Run, 'state'>): boolean => LIVE_RUN_STATES.has(run.state);

/** Words people read in the status column. `running` covers any live run. */
export const DISPLAY_LABEL: Record<DisplayState, string> = {
  draft: 'draft',
  todo: 'waiting on prereqs',
  ready: 'ready',
  running: 'in progress',
  failed: 'failed',
  blocked: 'blocked',
  verify: 'to verify',
  done: 'done',
  cancelled: 'cancelled',
  archived: 'archived',
};

export const RUN_LABEL: Record<RunState, string> = {
  queued: 'queued',
  starting: 'starting',
  working: 'working',
  idle: 'idle, at prompt',
  waiting_permission: 'waiting on permission',
  errored: 'errored',
  stuck: 'stuck',
  exited: 'exited',
  killed: 'stopped',
  interrupted: 'interrupted',
};

/** Tone classes map to colors in styles.css. */
export type Tone = 'ok' | 'live' | 'warn' | 'bad' | 'muted';

export function displayTone(s: DisplayState): Tone {
  switch (s) {
    case 'running':
      return 'live';
    case 'done':
      return 'ok';
    case 'failed':
      return 'bad';
    case 'verify':
    case 'blocked':
      return 'warn';
    case 'draft':
    case 'todo':
    case 'ready':
    case 'cancelled':
    case 'archived':
      return 'muted';
  }
}

export function runTone(s: RunState): Tone {
  switch (s) {
    case 'starting':
    case 'working':
    case 'queued':
      return 'live';
    case 'idle':
    case 'exited':
      return 'ok';
    case 'waiting_permission':
    case 'stuck':
    case 'interrupted':
      return 'warn';
    case 'errored':
      return 'bad';
    case 'killed':
      return 'muted';
  }
}

/** Signals under which Captain ended a run that never got going: a failure, not a Stop. */
const NEVER_STARTED = new Set(['spawn_failed', 'reconciler:never_started']);

/**
 * `killed` means Captain ended the process (§6.1). Nearly always the person pressed Stop, which
 * is no failure; a run that could not start is.
 */
export function runLabel(r: { state: RunState; lastSignal: string | null }): string {
  if (r.state === 'killed' && NEVER_STARTED.has(r.lastSignal ?? '')) return 'failed to start';
  return RUN_LABEL[r.state];
}

export function runStateTone(r: { state: RunState; lastSignal: string | null }): Tone {
  if (r.state === 'killed' && NEVER_STARTED.has(r.lastSignal ?? '')) return 'bad';
  return runTone(r.state);
}
