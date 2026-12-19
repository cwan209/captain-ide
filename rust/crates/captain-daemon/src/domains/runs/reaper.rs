//! Which runs look stuck (§6.3; TS `domains/runs/reaper.ts`): one rule, no probing of the agent.

use captain_core::{RunRecord, RunState};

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

/// A run someone took over is the person's, so it is never reaped. `last_output` is the in-memory
/// output time, newer than the throttled column.
pub fn stuck_runs(
    runs: &[RunRecord],
    now_ms: i64,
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
