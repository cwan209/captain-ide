//! A verifier whose process ended by itself, without a verdict: Claude crashed, was not signed in or
//! could not start. One that ran its turn and said nothing gets one more try; one that died may well
//! work a little later, so it is tried again after a pause, twice, before the person hears of it
//! (12/23: after a restart, each such check became a card).

use std::sync::Arc;
use std::time::Duration;

use super::{Flight, Panel, Verify};

/// Before each further try, after the first one that follows at once.
const PAUSES: [Duration; 2] = [Duration::from_secs(60), Duration::from_secs(5 * 60)];

/// Whether the process of one of a panel's verifiers ended by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Died {
    No,
    Yes,
    /// Its pause has begun.
    Paused,
}

/// What a new panel takes over from the one it replaces.
#[derive(Debug, Clone, Copy)]
pub(super) struct Kept {
    pub retried: bool,
    /// Its silent verifier was asked for its verdict (unsaid.rs).
    pub asked: bool,
    /// Tries after a pause so far.
    pub pauses: usize,
    pub since: i64,
    pub worded: i64,
}

impl Kept {
    pub(super) const fn first(since: i64, worded: i64) -> Self {
        Self {
            retried: false,
            asked: false,
            pauses: 0,
            since,
            worded,
        }
    }
}

impl Panel {
    /// For the panel that checks the same work once more.
    pub(super) fn again(&self) -> Kept {
        Kept {
            retried: true,
            asked: self.asked,
            pauses: self.pauses + usize::from(self.waits()),
            since: self.since,
            worded: self.worded,
        }
    }

    /// Whether another try follows a pause.
    pub(super) fn waits(&self) -> bool {
        self.retried && self.died != Died::No && self.pauses < PAUSES.len()
    }
}

impl Verify {
    /// Acts on `panel` once its pause is over. It stays in flight meanwhile: the task counts as
    /// being checked, a change to it still drops the check, and the next daemon starts it anew.
    pub(super) fn after_pause(self: &Arc<Self>, task_id: &str, panel: u64, run_id: &str) {
        let pause = {
            let mut st = self.lock();
            let Some(Flight::Panel(p)) = st.in_flight.get_mut(task_id) else {
                return;
            };
            if p.id != panel || p.died == Died::Paused {
                return;
            }
            p.died = Died::Paused;
            PAUSES.get(p.pauses).copied().unwrap_or_default()
        };
        let test = self.rt.config.test_ms("CAPTAIN_TEST_VERIFY_PAUSE_MS");
        let pause = test.map_or(pause, Duration::from_millis);
        tracing::warn!(
            task = task_id,
            ?pause,
            "a verifier's process ended without a verdict; trying again after a pause"
        );
        let me = Arc::clone(self);
        let (task_id, run_id) = (task_id.to_owned(), run_id.to_owned());
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(pause) => me.settle(&task_id, panel, &run_id),
                () = me.rt.shutdown.cancelled() => {}
            }
        });
    }
}

#[cfg(test)]
#[path = "died_tests.rs"]
mod tests;
