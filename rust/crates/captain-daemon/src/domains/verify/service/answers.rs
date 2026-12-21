//! Verifying again after someone answers a failed check.

use super::Verify;
use crate::run_control::short_id;
use captain_adapters::Origin;
use captain_core::{AskKind, TaskIntent};
use captain_protocol::CaptainError;
use std::sync::Arc;

impl Verify {
    /// A leader that answers a failed check ("this is out of scope", "I'll re-verify once the
    /// sibling merges") and then waits left the tree still for minutes on the Mac mini (12/17):
    /// nothing else verifies a task nobody is working on. So its answer re-verifies it;
    /// [`MAX_FAILED_CHECKS`] bounds the rounds before the person decides.
    pub(super) fn after_leader_answer(self: &Arc<Self>, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        if ask.kind != AskKind::VerifyFail || ask.route_to == "user" {
            return Ok(());
        }
        if let Some(task) = ask.task_id {
            self.recheck_if_idle(&task, "a leader answer")?;
        }
        Ok(())
    }

    /// The person answered a failed check routed to them (12/17: the answer reached nobody and
    /// nothing checked again). A live worker hears it from the asks domain as the person's words.
    /// The tree's leader is told here and the task is checked again once that leader's turn ends
    /// with nobody working on it; without a leader, at once.
    pub(super) async fn after_person_answer(
        self: &Arc<Self>,
        ask_id: &str,
    ) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        let (AskKind::VerifyFail, Some(task_id)) = (ask.kind, &ask.task_id) else {
            return Ok(());
        };
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let Some(leader) = self.asks.leader_for(&task.id)? else {
            return self.recheck_if_idle(&task.id, "the person's answer");
        };
        self.lock()
            .after_turn_of
            .entry(leader.id.clone())
            .or_default()
            .push(task.id.clone());
        let text = format!(
            "[captain] The person answered the failed check of \"{}\" ({}):\n{}\n\nAct on it now (add a subtask, or tell its worker what to change). When your turn ends with nobody working on the task, Captain checks it again.",
            task.title,
            short_id(&task.id),
            ask.answer.unwrap_or_default()
        );
        self.rt
            .run_control()
            .send_to_run(&leader.id, &text, Origin::System)
            .await?;
        Ok(())
    }

    /// Check a task again when nobody works on it: no live worker, no open subtask.
    pub(super) fn recheck_if_idle(
        self: &Arc<Self>,
        task_id: &str,
        why: &'static str,
    ) -> Result<(), CaptainError> {
        if !self.auto {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent != TaskIntent::Todo || self.lock().in_flight.contains_key(&task.id) {
            return Ok(());
        }
        // A live worker hears the answer and hands the task over again itself.
        if self.worker_of(&task.id)?.is_some_and(|w| w.state.is_live()) {
            return Ok(());
        }
        if self.open_kids(&task.id)? {
            return Ok(());
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(err) = me.verify(&task.id, None, None).await {
                tracing::error!(task = task.id, after = why, error = %err, "re-verification failed to start");
            }
        });
        Ok(())
    }

    pub(super) fn open_kids(&self, task_id: &str) -> Result<bool, CaptainError> {
        Ok(self
            .store
            .query(captain_core::Core::task_nodes)?
            .values()
            .any(|n| {
                n.task.parent_id.as_deref() == Some(task_id)
                    && n.task.archived_at.is_none()
                    && !matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            }))
    }
}
