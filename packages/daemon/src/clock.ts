/**
 * The daemon's clock. Production reads the wall clock; test builds can move it forward
 * (system.clockAdvance, §17.2) so a black-box test sees a 15-minute reaper timeout in a second.
 * Timers still fire on real time; whoever needs the moved clock listens to `onAdvance` and runs.
 */
export interface Clock {
  now: () => string;
  nowMs: () => number;
  /** Test builds only; the caller checks that. */
  advance: (ms: number) => void;
  onAdvance: (fn: () => void) => () => void;
}

export function createClock(base: () => number = Date.now): Clock {
  let offset = 0;
  const listeners = new Set<() => void>();
  const nowMs = () => base() + offset;
  return {
    nowMs,
    now: () => new Date(nowMs()).toISOString(),
    advance(ms) {
      offset += ms;
      for (const fn of listeners) fn();
    },
    onAdvance(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
  };
}

const UNIT_MS = { ms: 1, s: 1000, m: 60_000, h: 3_600_000 } as const;

/** "90s", "5m", "1.5h" → milliseconds. */
export function parseDuration(text: string): number {
  const m = /^(\d+(?:\.\d+)?)(ms|s|m|h)$/.exec(text);
  if (m?.[1] === undefined || m[2] === undefined) throw new Error(`not a duration: ${text}`);
  return Math.round(Number(m[1]) * UNIT_MS[m[2] as keyof typeof UNIT_MS]);
}
