//! A check Captain starts or finishes on its own can fail with nobody there to read the error: the
//! repository was moved away, the task's branch was deleted (exploratory G8, 12/22). It was a line
//! in daemon.log, and the task sat in verify for good. The person gets a card instead, with the
//! reason and what brings the task on.

use std::sync::Arc;

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, TaskIntent};
use captain_protocol::{AskReason, CaptainError, ErrorCode};

use super::{Verify, VerifyOut};
use crate::domains::scheduler::shadow::{Step, acting};
use crate::run_control::{cut_off, short_id};

/// How these cards start and go on: what the desktop app reads, and how the daemon finds one from
/// before cards had a reason.
const LEAD: &str = "Quoll could not ";
const WAITS: &str = " Nobody is checking the task now.";

/// What Captain was doing when it failed.
#[derive(Debug, Clone, Copy)]
pub(super) enum Failed {
    ToStart,
    ToFinish,
}

pub(super) fn is_ours(a: &Ask) -> bool {
    a.is_for(AskReason::NotChecked)
        || (a.is_card(AskReason::NotChecked, LEAD)
            && a.kind == AskKind::Stuck
            && a.body.contains(WAITS))
}

impl Verify {
    /// For a caller no person waits on: a failure is a card, and tests can be enough.
    /// `by`: what
    /// asks for the check, for the log.
    pub async fn verify_or_tell(
        self: &Arc<Self>,
        task_id: &str,
        by: &'static str,
    ) -> Result<VerifyOut, CaptainError> {
        self.about_to_check(task_id, by);
        let out = self
            .verify_since(task_id, None, None, self.log_head(), false)
            .await;
        if let Err(err) = &out {
            self.not_checked(task_id, Failed::ToStart, err);
        }
        out
    }

    /// Says so to the comparison with the next-step rule.
    pub(super) fn about_to_check(&self, task_id: &str, by: &'static str) {
        acting(&self.rt.bus, task_id, Step::Check, by);
    }

    /// Files the card, unless the task is being checked after all or no longer needs it. False
    /// when it could not be filed.
    pub(super) fn not_checked(&self, task_id: &str, failed: Failed, err: &CaptainError) -> bool {
        self.file_not_checked(task_id, failed, err)
            .inspect_err(|e| {
                tracing::error!(task = task_id, error = %e, "could not tell that a check failed");
            })
            .is_ok()
    }

    fn file_not_checked(
        &self,
        task_id: &str,
        failed: Failed,
        err: &CaptainError,
    ) -> Result<(), CaptainError> {
        if cut_off(err) {
            return Ok(());
        }
        let task = match self.store.query(|c| c.task_get(task_id)) {
            Ok(t) => t.task.task,
            // Deleted meanwhile.
            Err(e) if e.body.code == ErrorCode::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if task.archived_at.is_some()
            || !matches!(task.intent, TaskIntent::Verify | TaskIntent::Todo)
            || self.is_checking(&task.id)
        {
            return Ok(());
        }
        let what = match failed {
            Failed::ToStart => "verify",
            Failed::ToFinish => "finish the check of",
        };
        let hint = err
            .body
            .hint
            .as_ref()
            .map_or_else(String::new, |h| format!(" ({h})"));
        let body = format!(
            "{LEAD}{what} \"{}\": {}{hint}.{WAITS} Once that is fixed, verify it again: `capi task verify {}`. If you checked it yourself, set it to done.",
            task.title,
            err.body.message.trim().trim_end_matches('.'),
            short_id(&task.id)
        );
        let open = self.open_not_checked(&task.id)?;
        if open.iter().any(|a| a.text() == body) {
            return Ok(());
        }
        self.dismiss_all(open, "failed again")?;
        self.stuck_for(&task.id, Some(AskReason::NotChecked), body)
    }

    /// A check is under way again: what the card said is over.
    pub(super) fn close_not_checked(&self, task_id: &str) {
        let closed = self
            .open_not_checked(task_id)
            .and_then(|open| self.dismiss_all(open, "checked again"));
        if let Err(e) = closed {
            tracing::warn!(task = task_id, error = %e, "could not close the card of a failed check");
        }
    }

    /// Whether a check of the task is under way.
    #[must_use]
    pub fn is_checking(&self, task_id: &str) -> bool {
        self.lock().in_flight.contains_key(task_id)
    }

    /// As a fault would: nothing hears of it.
    #[cfg(test)]
    pub(crate) fn lose(&self, task_id: &str) {
        self.lock().in_flight.remove(task_id);
    }

    fn open_not_checked(&self, task_id: &str) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: Some(task_id.to_owned()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        open.retain(is_ours);
        Ok(open)
    }

    fn dismiss_all(&self, asks: Vec<Ask>, why: &str) -> Result<(), CaptainError> {
        for a in asks {
            let p = DismissParams {
                id: a.id,
                reason: Some(why.to_owned()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "not_checked_tests.rs"]
mod tests;
