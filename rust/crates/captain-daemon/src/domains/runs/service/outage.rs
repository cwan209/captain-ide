//! An agent stopped by an error that passes: the API is overloaded or down, the network is gone.
//! Claude Code tries for some minutes; then the agent sat at its prompt until the person told it to
//! go on, one agent after the other, and an outage at night stopped everything until the morning
//! (exploratory I93, 12/23). Captain tells it to go on, after growing pauses.

use std::collections::HashMap;
use std::time::Duration;

use super::{Runs, lock};
use crate::runtime::Runtime;

const GO_ON: &str = "Your last turn ended because Claude's servers could not be reached or were overloaded. Continue with your task from where you stopped.";
const FIRST_MS: i64 = 60_000;
const LONGEST_MS: i64 = 60 * 60_000;
/// About seven hours: what still fails then does not pass by itself.
const MAX_TRIES: u32 = 12;

/// Failures in a row, by run.
#[derive(Debug, Default)]
pub(crate) struct Outages(HashMap<String, u32>);

impl Outages {
    /// One more failure of `run`: the pause before the next try, `None` when it was the last.
    pub(crate) fn failed(&mut self, run: &str, first: i64) -> Option<(u32, i64)> {
        let n = self.0.entry(run.to_owned()).or_default();
        *n += 1;
        if *n > MAX_TRIES {
            self.0.remove(run);
            return None;
        }
        let pause = first.saturating_mul(1_i64 << (*n - 1).min(10));
        Some((*n, pause.min(LONGEST_MS)))
    }

    /// Nothing got `run` out of its `n`th failure in a row meanwhile.
    pub(crate) fn still(&self, run: &str, n: u32) -> bool {
        self.0.get(run) == Some(&n)
    }

    /// True when `run` was in an outage until now.
    pub(crate) fn over(&mut self, run: &str) -> bool {
        self.0.remove(run).is_some()
    }
}

pub(crate) fn first_pause(rt: &Runtime) -> i64 {
    rt.config
        .test_ms("CAPTAIN_TEST_OUTAGE_MS")
        .and_then(|ms| i64::try_from(ms).ok())
        .unwrap_or(FIRST_MS)
}

/// Waits `ms`; false when the daemon stops first. By the clock, not one long sleep: that stands
/// still while the computer sleeps.
pub(crate) async fn pause(rt: &Runtime, ms: i64) -> bool {
    let due = rt.clock.now_ms() + ms;
    while rt.clock.now_ms() < due {
        let left = u64::try_from(due - rt.clock.now_ms()).unwrap_or(0);
        tokio::time::sleep(Duration::from_millis(left.clamp(10, 5000))).await;
        if rt.shutdown.is_cancelled() {
            return false;
        }
    }
    true
}

impl Runs {
    /// `run` failed with an error that passes. Which failure in a row it is, when Captain tries again.
    pub(super) fn try_again_later(&self, run_id: &str) -> Option<u32> {
        let me = self.me()?;
        let (n, ms) = lock(&self.outages).failed(run_id, first_pause(&self.rt))?;
        let id = run_id.to_owned();
        tokio::spawn(async move {
            if !pause(&me.rt, ms).await {
                return;
            }
            if lock(&me.outages).still(&id, n) && !me.tell_to_go_on(&id, GO_ON).await {
                me.outage_is_over(&id);
            }
        });
        Some(n)
    }

    /// Whether the run's last turn failed with an error that passes and it got nothing done since.
    pub(super) fn in_outage(&self, run_id: &str) -> bool {
        lock(&self.outages).0.contains_key(run_id)
    }

    /// The run got something done, ended, or failed for another reason.
    pub(super) fn outage_is_over(&self, run_id: &str) {
        if lock(&self.outages).over(run_id) {
            self.close_failed_turn(run_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pauses_grow_to_an_hour_and_end() {
        let mut o = Outages::default();
        let mut next = || o.failed("r", FIRST_MS).map(|(_, ms)| ms / 60_000);
        let pauses: Vec<_> = std::iter::from_fn(&mut next).collect();
        assert_eq!(pauses, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60, 60, 60]);
        assert_eq!(next(), Some(1), "a later outage starts anew");
    }
}
