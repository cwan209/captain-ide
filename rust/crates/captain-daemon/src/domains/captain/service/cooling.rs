//! A conversation nobody goes on with. Claude keeps what it has read for an hour; after that the
//! next message pays for reading all of it anew, at twice the price of new text: one "good" after
//! 97 minutes cost $2.07 (a day with real Claude, 12/24). So shortly before the hour is over a long
//! conversation is replaced by a fresh one, while reading it is still cheap.

use captain_core::{CaptainHistoryParams, Run, RunState};

use super::Captain;
use crate::clock::ms_from_iso;

/// Later than this after the quiet began to count, the hour may be over, as after the computer
/// slept: then the checkpoint itself would pay for all of it.
const IN_TIME_MS: i64 = 7 * 60_000;

/// `quiet`: how long nothing was said.
fn in_time(quiet: i64, after: i64) -> bool {
    (after..after + IN_TIME_MS).contains(&quiet)
}

impl Captain {
    pub(super) fn cooling(&self, live: &Run) -> bool {
        let long = |p| p >= self.opts.checkpoint_idle_ctx_pct;
        if live.state != RunState::Idle || !live.ctx_pct.is_some_and(long) {
            return false;
        }
        let newest = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(1),
        });
        let Some(at) = newest
            .ok()
            .and_then(|p| ms_from_iso(&p.items.last()?.created_at))
        else {
            return false;
        };
        let quiet = self.rt.clock.now_ms() - at;
        in_time(quiet, self.opts.checkpoint_idle_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::in_time;

    #[test]
    fn not_too_early_and_not_too_late() {
        let min = |m: i64| m * 60_000;
        assert!(!in_time(min(49), min(50)));
        assert!(in_time(min(50), min(50)));
        assert!(!in_time(min(57), min(50)));
    }
}
