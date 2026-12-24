//! Whether a variant waits on its own question. A worker may end its turn to wait, or wait inside it
//! with `capi wait`: the second kind read as `running` all along (real eval, 12/22).

use std::sync::PoisonError;

use captain_core::{Run, RunState, TrialOutcome};
use serde_json::Value;

use super::super::{Phase, Trials};
use crate::events::Committed;

impl Trials {
    /// Shows a live variant as `asked` while a question of its run is open, else as `running`.
    pub(crate) fn follow_asks(&self, run: &Run) {
        // Two at once could write their outcomes in the wrong order.
        let _held = self.asking.lock().unwrap_or_else(PoisonError::into_inner);
        if !run.state.is_live() {
            return;
        }
        let asked = self.open_asks_of(run) > 0;
        // Idle with nothing open: its turn is over, or the answer is about to start the next one.
        if !asked && run.state == RunState::Idle {
            return;
        }
        if self.set_asked(&run.id, asked) {
            let outcome = if asked {
                TrialOutcome::Asked
            } else {
                TrialOutcome::Running
            };
            self.mark(&run.id, outcome);
        }
    }

    /// A question was asked, answered or closed: nothing about the run itself need change then.
    pub(crate) fn asks_changed(&self) {
        let working: Vec<String> = self
            .lock()
            .variants
            .values()
            .filter_map(|l| match &l.phase {
                Phase::Working { run } => Some(run.clone()),
                _ => None,
            })
            .collect();
        for id in working {
            match self.store.query(|c| c.run_get(&id)) {
                Ok(seen) => self.follow_asks(&seen.run),
                Err(e) => tracing::warn!(run = id, error = %e, "could not read a trial run"),
            }
        }
    }
}

/// Bus listener, under the store lock: only reads the batch.
pub(crate) fn touches_asks(batch: &Committed) -> bool {
    batch.0.iter().any(|e| {
        e.json
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.starts_with("ask."))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use captain_core::{AskKind, CreateAskParams, RunRole};
    use captain_protocol::AskReason;
    use serde_json::json;

    use super::*;
    use crate::testkit::{Harness, create, live_run};

    /// Full black-box run, 12/24: the card came at the moment the person answered the agent.
    #[tokio::test]
    async fn a_card_that_says_the_agent_stands_still_is_no_question_of_its_own() {
        let h = Harness::new(true).await;
        let trials = Trials::new(
            Arc::clone(&h.rt),
            Arc::clone(&h.store),
            Arc::clone(&h.domains.worktrees),
        );
        let task = create(&h.store, json!({"title": "t"})).id;
        let run = live_run(&h.store, Some(&task), RunRole::Worker);
        let ask = |actor: &str, kind: AskKind, reason: Option<AskReason>| {
            let p = CreateAskParams {
                body: "b".into(),
                task_id: Some(task.clone()),
                run_id: Some(run.id.clone()),
                kind: Some(kind),
                reason,
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            h.store
                .command_as(actor, |c, ctx| c.ask_create(ctx, &p))
                .unwrap();
        };
        ask("system", AskKind::Stuck, Some(AskReason::Stalled));
        assert_eq!(trials.open_asks_of(&run), 0);
        ask(&format!("run:{}", run.id), AskKind::Question, None);
        assert_eq!(trials.open_asks_of(&run), 1);
    }
}
