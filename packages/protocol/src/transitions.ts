import type { RunState } from './enums.ts';

/** Run state machine (§6.1), defined once for daemon, UI and CLI. */
export const RUN_TRANSITIONS: Readonly<Record<RunState, readonly RunState[]>> = {
  queued: ['starting', 'killed'],
  starting: ['working', 'idle', 'errored', 'stuck', 'exited', 'killed', 'interrupted'],
  working: ['idle', 'waiting_permission', 'errored', 'stuck', 'exited', 'killed', 'interrupted'],
  idle: ['working', 'exited', 'killed', 'interrupted'],
  waiting_permission: ['working', 'idle', 'errored', 'exited', 'killed', 'interrupted'],
  errored: ['working', 'idle', 'exited', 'killed', 'interrupted'],
  // A late hook signal brings a stuck run back.
  stuck: ['working', 'idle', 'waiting_permission', 'errored', 'exited', 'killed', 'interrupted'],
  // Terminal. Resuming a session creates a new run with resumedFrom set.
  exited: [],
  killed: [],
  interrupted: [],
};

export function canTransition(from: RunState, to: RunState): boolean {
  return RUN_TRANSITIONS[from].includes(to);
}

export function isTerminal(state: RunState): boolean {
  return RUN_TRANSITIONS[state].length === 0;
}

/** States in which the run holds a process (counts against concurrency limits). */
export function isLive(state: RunState): boolean {
  return state !== 'queued' && !isTerminal(state);
}
