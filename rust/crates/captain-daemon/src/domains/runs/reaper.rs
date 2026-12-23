//! Which runs look stuck (§6.3; TS `domains/runs/reaper.ts`): one rule, no probing of the agent.

use std::time::{Duration, SystemTime};

use captain_core::{RunRecord, RunState};
use tokio::time::Instant;

use crate::clock::ms_from_iso;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReaperLimits {
    /// `working` with neither a hook signal nor pty output for this long → stuck.
    pub silent_ms: i64,
    /// `starting` without `SessionStart` for this long → stuck: usually a dialog.
    pub starting_ms: i64,
}

pub const DEFAULT_REAPER_LIMITS: ReaperLimits = ReaperLimits {
    silent_ms: 15 * 60_000,
    starting_ms: 60_000,
};

/// Notices that the computer slept: its clock went on, the timers did not. An agent was not silent
/// in that time, it did not run either (12/23: a card for each working agent at every wake-up).
#[derive(Debug)]
pub struct Awake {
    seen: (SystemTime, Instant),
    /// The daemon's clock when it last woke up (ms).
    since_ms: i64,
}

/// Clocks are set right by a few seconds now and then.
const SLEPT: Duration = Duration::from_secs(20);

impl Default for Awake {
    fn default() -> Self {
        Self {
            seen: (SystemTime::now(), Instant::now()),
            since_ms: 0,
        }
    }
}

impl Awake {
    /// Since when it has been awake; `now_ms` is the daemon's clock, for this look.
    pub fn since(&mut self, wall: SystemTime, timers: Instant, now_ms: i64) -> i64 {
        let went_on = wall.duration_since(self.seen.0).unwrap_or_default();
        if went_on > timers.duration_since(self.seen.1) + SLEPT {
            self.since_ms = now_ms;
        }
        self.seen = (wall, timers);
        self.since_ms
    }
}

/// A run someone took over is the person's, so it is never reaped. `last_output` is the in-memory
/// output time, newer than the throttled column.
pub fn stuck_runs(
    runs: &[RunRecord],
    now_ms: i64,
    awake_since_ms: i64,
    limits: ReaperLimits,
    last_output: impl Fn(&str) -> Option<i64>,
) -> Vec<&RunRecord> {
    let t = |s: &Option<String>| s.as_deref().and_then(ms_from_iso).unwrap_or(0);
    runs.iter()
        .filter(|r| {
            if r.run.taken_over {
                return false;
            }
            let limit = match r.run.state {
                RunState::Working => limits.silent_ms,
                RunState::Starting => limits.starting_ms,
                _ => return false,
            };
            let last = [
                awake_since_ms,
                t(&r.run.started_at),
                t(&r.run.last_signal_at),
                t(&r.last_output_at),
                last_output(&r.run.id).unwrap_or(0),
            ]
            .into_iter()
            .max()
            .unwrap_or(0);
            now_ms - last > limit
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sleep_is_the_clock_running_on_without_the_timers() {
        const MIN: Duration = Duration::from_secs(60);
        let (wall, timers) = (SystemTime::now(), Instant::now());
        let mut a = Awake {
            seen: (wall, timers),
            since_ms: 0,
        };
        assert_eq!(a.since(wall + MIN, timers + MIN, 1), 0);
        // Eight hours asleep.
        let woke = wall + 480 * MIN;
        assert_eq!(a.since(woke, timers + 2 * MIN, 2), 2);
        assert_eq!(a.since(woke + MIN, timers + 3 * MIN, 3), 2);
        // The clock set back is no sleep.
        assert_eq!(a.since(wall, timers + 4 * MIN, 4), 2);
    }
}
