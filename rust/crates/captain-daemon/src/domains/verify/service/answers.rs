//! Verifying again after someone answers a failed check.

use super::Verify;
use crate::run_control::short_id;
use captain_adapters::Origin;
use captain_core::domains::asks::AnswerParams;
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{
    Ask, AskKind, AskState, Run, RunRole, RunState, TaskIntent, VerdictResult, VerdictStage,
};
use captain_protocol::{CaptainError, ErrorCode};
use std::sync::Arc;

/// The answer a failed check offers: take the result as it is. The desktop card shows it in the
/// person's language and sends these words.
pub const ACCEPT: &str = "Accept as is";

/// The person took a failed check's result as it is (nobody else can: the caller says who answers).
#[must_use]
pub fn accepts(ask: &Ask, answer: &str) -> bool {
    ask.kind == AskKind::VerifyFail
        && ask.options.iter().any(|o| o == ACCEPT)
        && answer.trim() == ACCEPT
}

/// Whether an agent's answer is that one, with a reason behind it or not.
fn means_accept(ask: &Ask, answer: &str) -> bool {
    let said = answer.trim().get(..ACCEPT.len());
    ask.kind == AskKind::VerifyFail && said.is_some_and(|s| s.eq_ignore_ascii_case(ACCEPT))
}

/// A leader that answered a failed check with the person's button changed nothing: the same check
/// ran again and failed the same way, with the whole tree waiting (real Claude, 12/23). So it did
/// with its reason behind the words, where another task's work was not there yet (12/27).
pub fn only_the_person_accepts(
    ask: &Ask,
    p: &AnswerParams,
    actor: &str,
) -> Result<(), CaptainError> {
    if actor == "user" || ask.state != AskState::Open || !means_accept(ask, &p.text) {
        return Ok(());
    }
    let id = short_id(&ask.id);
    let task = ask
        .task_id
        .as_deref()
        .map_or_else(|| "<task>".to_owned(), short_id);
    Err(CaptainError::new(
        ErrorCode::Forbidden,
        format!("only the person can accept the result of {id} as it is"),
    )
    .with_hint(format!(
        "a criterion that needs another task's work, which is not on this branch yet: leave {id} open until that task is done, then have the worker of {task} merge it in and hand over again (`capi run send`); what the check could not see: log it first (`capi task log {task} --kind evidence --text \"…\"`, with the path of a screenshot), then answer, which starts the next check; what is missing: add a subtask; to have it accepted: `capi ask route {id} --route-to user`"
    )))
}

impl Verify {
    /// The person accepted a result that did not pass (#578): a check that keeps failing for a
    /// reason outside the task left no way to finish it but editing its criteria. Recorded as a
    /// pass that says so and keeps the findings, since only a passed task ships.
    fn accepted(&self, task_id: &str) -> Result<(), CaptainError> {
        let last = self
            .store
            .query(|c| c.verdict_list(task_id))?
            .into_iter()
            .next();
        let found = last.as_ref().map_or("", |v| v.summary.as_str());
        self.record(&RecordVerdictParams {
            run_id: self.worker_of(task_id)?.map(|w| w.id),
            task_id: task_id.to_owned(),
            verifier_run_id: None,
            stage: VerdictStage::Verifier,
            result: VerdictResult::Pass,
            passed: last.as_ref().and_then(|v| v.passed),
            total: last.as_ref().and_then(|v| v.total),
            summary: format!("Accepted as is by the person. The check had found:\n{found}"),
        })?;
        // Not past work added since the check: finishing now would land the tree without it.
        self.move_to(task_id, |c, task| {
            Ok(if c.open_work_under(&task.id)? {
                task.intent
            } else {
                TaskIntent::Done
            })
        })?;
        Ok(())
    }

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
        if accepts(&ask, ask.answer.as_deref().unwrap_or_default()) {
            return self.accepted(task_id);
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let Some(leader) = self.asks.leader_for(&task.id)? else {
            return self.recheck_if_idle(&task.id, "the person's answer");
        };
        self.after_turn_of.update(|m| {
            m.entry(leader.id.clone())
                .or_default()
                .push(task.id.clone());
        });
        let text = format!(
            "[capi] The person answered the failed check of \"{}\" ({}):\n{}\n\nAct on it now (add a subtask, or tell its worker what to change). When your turn ends with nobody working on the task, Quoll checks it again.",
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

    /// The tasks to check again now that this leader's turn ended. One that a restart cut short goes
    /// on as another run, and it is that run's turn that counts.
    pub(super) fn waiting_for(&self, run: &Run) -> Vec<String> {
        if run.role != RunRole::Leader || run.state == RunState::Interrupted {
            return Vec::new();
        }
        let ids = self.store.query(|c| c.run_and_before(&run.id));
        let mut tasks = Vec::new();
        for id in ids.unwrap_or_else(|_| vec![run.id.clone()]) {
            if let Some(waiting) = self.after_turn_of.get(&id) {
                self.after_turn_of.forget(&id);
                tasks.extend(waiting);
            }
        }
        tasks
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
            if let Err(err) = me.verify_or_tell(&task.id, why).await {
                tracing::error!(task = task.id, after = why, error = %err, "re-verification failed to start");
            }
        });
        Ok(())
    }
}
