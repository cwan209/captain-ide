//! Answers to Captain's own asks. The asks domain used to send them to Captain's run, and only
//! when that run was live: an answer given while Captain was off (stopped, exited, the daemon
//! restarting) was dropped without a trace (desktop acceptance 12/20, reproduced on the Mac mini).
//! Here an answer is Captain input like a dock message: it starts Captain when it is off.

use captain_core::{AskKind, AskState, Origin};

use super::Captain;
use crate::domains::captain::chat::Pending;
use crate::run_control::short_id;

impl Captain {
    /// An ask was answered: Captain hears the answers to its own asks; the workspace trust card
    /// has its own handling.
    pub(super) async fn on_ask_answered(&self, ask_id: &str, by: &str) {
        let Ok(got) = self.store.query(|c| c.ask_get(ask_id)) else {
            return;
        };
        let ask = got.ask;
        if ask.state != AskState::Answered {
            return;
        }
        // A plan review's answer is a send back, which the plans domain tells Captain.
        if ask.kind == AskKind::PlanReview {
            return;
        }
        if ask.author != "captain" {
            if by == "user" {
                self.on_trust_answered(&ask).await;
            }
            return;
        }
        let answer = ask.answer.clone().unwrap_or_default();
        let id = short_id(&ask.id);
        // The person's answer reaches Captain as the person's own words (#132); anyone else's
        // stays tagged, so it can't grant what only the person can.
        let p = if by == "user" {
            Pending {
                origin: Origin::User,
                text: format!("Answer to your question {id}:\n{answer}"),
            }
        } else {
            Pending {
                origin: Origin::Agent,
                text: format!("Answer to your question {id} from {by}:\n{answer}"),
            }
        };
        self.hear(p).await;
    }

    /// Captain input that must not be lost: held while the person has Captain's terminal,
    /// otherwise delivered, starting Captain when it is off.
    async fn hear(&self, p: Pending) {
        let _g = self.serial.lock().await;
        if self.lock().shutting_down {
            return;
        }
        if self.held_for_person() {
            self.lock().backlog.push(p);
            return;
        }
        match self.deliver(p).await {
            Ok((_, run, _)) => tracing::info!(run, "answer delivered to Captain"),
            Err(e) => tracing::warn!(error = %e, "answer to Captain not delivered"),
        }
    }
}
