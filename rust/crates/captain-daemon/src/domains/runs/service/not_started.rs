//! An agent the daemon could not start again after a restart. Its card says what is in the way and
//! to restart once that is settled; the restart then did nothing about it, and eight tasks of ten
//! stood still after the person had done just that (LD71, 12/24). So it is kept with what safe mode
//! leaves (`safe_mode.rs`), and every start tries it once more while its card is open.

use captain_core::{AskKind, AskState, CreateAskParams, Run, RunState};
use captain_protocol::CaptainError;

use super::Runs;
use super::safe_mode::Left;
use crate::domains::asks::with_fix;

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
        let card = self.file_ask(&CreateAskParams {
            body: format!(
                "{what}: {} Start it again, or restart the daemon: it tries again then.",
                with_fix(e)
            ),
            task_id: run.task_id.clone(),
            run_id: Some(run.id.clone()),
            kind: Some(AskKind::Interrupted),
            ..CreateAskParams::default()
        });
        // Without its card nobody could say that it need not go on.
        if card.is_some() {
            self.leave(vec![Left {
                run_id: run.id.clone(),
                was,
                killed_children,
                card,
            }]);
        }
    }

    /// Whether `card` still waits; it closes, since the run is tried again now. One the person
    /// closed says that it is not wanted.
    pub(super) fn still_waits(&self, card: &str) -> bool {
        let open = self
            .get_ask(card)
            .is_some_and(|a| a.state == AskState::Open);
        if open {
            self.dismiss(card, "Captain restarted and tries again");
        }
        open
    }
}
