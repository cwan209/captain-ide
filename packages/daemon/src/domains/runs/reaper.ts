import type { RunRecord } from '@captain/core';

export interface ReaperLimits {
  /** `working` with neither a hook signal nor pty output for this long → stuck (§6.3, default 15 min). */
  silentMs: number;
  /** `starting` without SessionStart for this long → stuck (§6.1, default 60 s): usually a dialog. */
  startingMs: number;
}

export const DEFAULT_REAPER_LIMITS: ReaperLimits = { silentMs: 15 * 60_000, startingMs: 60_000 };

/**
 * Which runs look stuck at `nowMs` (§6.3): one rule, no probing of the agent. A run someone took
 * over is the person's, so it is never reaped. `lastOutputMs` is the in-memory output time, newer
 * than the throttled column.
 */
export function stuckRuns(
  runs: readonly RunRecord[],
  nowMs: number,
  limits: ReaperLimits,
  lastOutputMs: (id: string) => number | undefined,
): RunRecord[] {
  const t = (s: string | null) => (s === null ? 0 : Date.parse(s));
  return runs.filter((r) => {
    if (r.takenOver) return false;
    if (r.state !== 'working' && r.state !== 'starting') return false;
    const last = Math.max(
      t(r.startedAt),
      t(r.lastSignalAt),
      t(r.lastOutputAt),
      lastOutputMs(r.id) ?? 0,
    );
    const limit = r.state === 'starting' ? limits.startingMs : limits.silentMs;
    return nowMs - last > limit;
  });
}
