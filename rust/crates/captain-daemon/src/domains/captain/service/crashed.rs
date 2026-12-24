//! Captain's own process died while the daemon stayed up. What it was answering and the messages
//! queued behind that went with it, and nothing said so (exploratory test 12/22): it is started
//! again and told what may be unanswered, as after a daemon restart (`unanswered`).

use captain_core::{AskKind, CreateAskParams, Origin, Run, RunState};

use super::{Captain, Pending, unanswered};
use crate::domains::runs::ended_for_restart;
use crate::domains::runs::service::early_exit::never_worked;

/// Starts in a row that end before a single turn does: the message itself may be what kills it.
const TRIES: u8 = 2;

impl Captain {
    /// A run stopped on request ends `killed`; Claude closed by hand exits 0. Both stay closed. One
    /// that ends at its start has a card of its own (`runs/service/early_exit.rs`).
    fn crashed(run: &Run) -> bool {
        run.state == RunState::Exited
            && run.exit_code != Some(0)
            && !ended_for_restart(run)
            && !never_worked(run)
    }

    /// True when `run` crashed with messages unanswered, which are then taken care of here.
    pub(super) fn pick_up_after_crash(&self, run: &Run) -> bool {
        if !Self::crashed(run) {
            return false;
        }
        let cut = match self.unanswered(run) {
            Ok(Some(cut)) => cut,
            Ok(None) => return false,
            Err(e) => {
                tracing::error!(error = %e, "captain: the history could not be read after a crash");
                return false;
            }
        };
        let tries = {
            let mut st = self.lock();
            st.crashes += 1;
            st.crashes
        };
        if tries > TRIES {
            self.lock().crashes = 0;
            self.note(&run.id, "Quoll kept stopping; not started again");
            self.ask_after_crashes(&unanswered::list(&cut));
            return true;
        }
        self.note(&run.id, "Quoll stopped unexpectedly; starting it again");
        let text = unanswered::told(unanswered::CRASHED, &cut);
        let list = unanswered::list(&cut);
        let Some(me) = self.me.upgrade() else {
            return true;
        };
        tokio::spawn(async move {
            let _g = me.serial.lock().await;
            if me.lock().shutting_down {
                return;
            }
            let p = Pending {
                origin: Origin::System,
                text,
            };
            if let Err(e) = me.deliver(p).await {
                tracing::error!(error = %e, "captain: could not start again after a crash");
                me.ask_after_crashes(&list);
            }
        });
        true
    }

    pub(super) fn ask_after_crashes(&self, list: &str) {
        let p = CreateAskParams {
            body: format!(
                "Quoll stopped unexpectedly and could not go on. Write to it to start it again. It may not have answered or handled:\n\n{list}"
            ),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            tracing::error!(error = %e, "captain: could not tell the person about the crash");
        }
    }
}
