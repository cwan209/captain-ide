//! The answer to an agent's question is recorded first and given to the agent after that. A daemon
//! that stopped in between forgot it: the card was gone, and the agent waited for good or went on
//! without it (exploratory test, 12/24). `answers-untold.json` keeps such answers for the next one.
//! Once a run has a message, its own `unread.json` looks after it.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::{Ask, AskKind, AskState};
use captain_protocol::ErrorCode;

use super::{Asks, goes_on};
use crate::domains::heard::agents_are_back;
use crate::domains::runs::service::posts;
use crate::domains::verify::in_flight::InFlightFile;
use crate::run_control::short_id;

/// With what the last daemon left in it.
pub(super) fn file(home: &Path) -> InFlightFile<String> {
    let file = InFlightFile::named(home, "answers-untold.json");
    file.load();
    file
}

impl Asks {
    /// Posts the words the person agreed to on this card.
    pub(super) fn post(self: &Arc<Self>, ask: Ask, again: bool) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.rt.run_control().post_agreed(&ask, again).await;
            if !me.rt.shutdown.is_cancelled() {
                me.untold.forget(&ask.id);
            }
        });
    }

    /// Gives the answer `by` gave to the run that asked.
    pub(super) fn tell_asker(self: &Arc<Self>, ask: Ask, by: String) {
        let me = Arc::clone(self);
        tokio::spawn(async move {
            me.tell_answer(&ask, &by).await;
            // A stopping daemon may have been refused: the next one tells it.
            if !me.rt.shutdown.is_cancelled() {
                me.untold.forget(&ask.id);
            }
        });
    }

    async fn tell_answer(&self, ask: &Ask, by: &str) {
        let Some(asker) = ask.run_id.as_deref() else {
            return;
        };
        let (id, answer) = (short_id(&ask.id), ask.answer.as_deref().unwrap_or_default());
        let up = self.carrying_on(asker);
        let rc = self.rt.run_control();
        // The daemon's card about an agent that did not come back after a restart. Nobody asked and
        // nobody is up, so the words went nowhere and the task stood still (exploratory test, 12/25).
        if ask.kind == AskKind::Interrupted && up.is_none() {
            let origin = if by == "user" {
                Origin::User
            } else {
                Origin::Agent
            };
            rc.go_on_with_answer(asker, answer, origin).await;
            return;
        }
        // The person's answer reaches the agent as the person's own words (#132); a leader's
        // or Captain's stays relayed, so it can't grant what only the person can.
        let (run, text, origin) = if by == "user" {
            let went = goes_on::note(ask);
            let text = format!("Answer to your question {id}:{went}\n{answer}");
            if ask.kind == AskKind::Stuck {
                // Answering "Claude is not trusted here" means "go again" (#342).
                if rc.start_again_after_trust(asker).await {
                    return;
                }
                (up.unwrap_or_else(|| asker.to_owned()), text, Origin::User)
            } else {
                let Some(up) = up else { return };
                (up, text, Origin::User)
            }
        } else {
            let Some(up) = up else { return };
            let text = format!(
                "[Quoll] Answer to your question {id} from {by}:{}\n{answer}",
                goes_on::note(ask)
            );
            (up, text, Origin::Agent)
        };
        if let Err(e) = rc.send_to_run(&run, &text, origin).await {
            // An ended run has nobody to tell; that is not worth a warning.
            if ask.kind != AskKind::Stuck || e.body.code != ErrorCode::Conflict {
                tracing::warn!(run_id = run, error = %e, "could not tell a run about an ask");
            }
        }
    }

    /// The answers the last daemon did not get to, once the agents are back.
    pub(super) fn tell_untold(self: &Arc<Self>) {
        let left = self.untold.all();
        if left.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if !agents_are_back(&me.rt, &me.store).await {
                return;
            }
            for (id, by) in left {
                match me.store.query(|c| c.ask_get(&id)) {
                    Ok(got) if posts::is_agreed(&got.ask) => me.post(got.ask, true),
                    Ok(got) if got.ask.state == AskState::Answered => me.tell_asker(got.ask, by),
                    // Deleted with its task.
                    _ => me.untold.forget(&id),
                }
            }
        });
    }
}
