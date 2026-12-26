//! An agent the daemon could not start again after a restart. Its card says what is in the way and
//! to restart once that is settled; the restart then did nothing about it, and eight tasks of ten
//! stood still after the person had done just that (LD71, 12/24). So it is kept with what safe mode
//! leaves (`safe_mode.rs`), and every start tries it once more while its card is open.

use captain_core::{AskKind, AskState, CreateAskParams, Run, RunState};
use captain_protocol::CaptainError;

use super::Runs;
use super::never_started::starts_again;
use super::safe_mode::Left;
use crate::domains::asks::with_fix;
use crate::run_control::{cut_off, stopped_early};

impl Runs {
    /// `what`: the card's beginning, which says what failed; the reason and the way on follow it.
    pub(super) fn could_not_start(
        &self,
        run: &Run,
        was: RunState,
        killed_children: bool,
        what: &str,
        e: &CaptainError,
    ) {
        // Its task was paused, split or finished meanwhile: a card sent the person to start an agent
        // that nobody wants (exploratory test, 12/26).
        if stopped_early(e) {
            return;
        }
        // A verifier, a trial and Captain itself are taken up by their own domains.
        let again = starts_again(run);
        // The daemon's own stop is no failure: the next one goes on, and there is nothing to tell.
        if again && cut_off(e) {
            self.leave(vec![Left {
                run_id: run.id.clone(),
                was,
                killed_children,
                card: None,
            }]);
            return;
        }
        let then = if again {
            ", or restart the daemon: it tries again then"
        } else {
            ""
        };
        let card = self.file_ask(&CreateAskParams {
            body: format!("{what}: {} Start it again{then}.", with_fix(e)),
            task_id: run.task_id.clone(),
            run_id: Some(run.id.clone()),
            kind: Some(AskKind::Interrupted),
            ..CreateAskParams::default()
        });
        // Without its card nobody could say that it need not go on.
        if again && card.is_some() {
            self.leave(vec![Left {
                run_id: run.id.clone(),
                was,
                killed_children,
                card,
            }]);
        }
    }

    /// The words written on such a card did not get its agent going either: a card again, or the
    /// task would stand still with nobody told.
    pub(in crate::domains::runs) fn still_not_started(&self, run_id: &str, e: &CaptainError) {
        let waits = self
            .get(run_id)
            .and_then(|run| Ok(self.answers_for(&run)?.map(|_| run)));
        match waits {
            Ok(Some(run)) => {
                let what =
                    format!("Run {run_id} was written to after it ended; starting it failed");
                self.could_not_start(&run, RunState::Working, false, &what, e);
            }
            // Its task is paused or being checked: no agent goes on with it now.
            Ok(None) => tracing::info!(run_id, error = %e, "nobody to hear an answer"),
            Err(e) => tracing::warn!(run_id, error = %e, "could not read a run"),
        }
    }

    /// Whether `card` still waits; it closes, since the run is tried again now. One the person
    /// closed says that it is not wanted.
    pub(super) fn still_waits(&self, card: &str) -> bool {
        let open = self
            .get_ask(card)
            .is_some_and(|a| a.state == AskState::Open);
        if open {
            self.dismiss(card, "Quoll restarted and tries again");
        }
        open
    }
}
