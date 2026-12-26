//! A worker or leader whose run was recorded but whose process a daemon stop came before
//! (exploratory D3, 12/22). The scheduler starts a task once, so with its run marked killed the
//! task waited in todo for good, and nobody was told.

use captain_core::{Run, RunRole, RunState, Task};

use super::quiet_resume::Later;
use super::resume_again::Again;
use super::{InterruptedRun, RESUME_NOTE_LOSSY, RecoveryReport, Runs, task_brief};
use crate::run_control::{Resume, StartRunRequest};

/// Whether a queued run is started again. Captain's is the Captain domain's, a verifier's the
/// verify domain's and a trial's the trials domain's.
pub(super) fn starts_again(run: &Run) -> bool {
    matches!(run.role, RunRole::Worker | RunRole::Leader) && run.trial_id.is_none()
}

impl Runs {
    /// Whether the daemon stopped before the agent said what its session is called. Nothing opens it
    /// then: four tries took over a minute, and ended in a card for the person (12/26).
    fn session_unknown(&self, item: &InterruptedRun) -> bool {
        let run = &item.run.run;
        item.was == RunState::Starting
            && run.resumed_from.is_none()
            && starts_again(run)
            && self
                .adapter(&run.adapter)
                .is_ok_and(|a| a.names_own_session())
    }

    /// Starts `item`'s work again if its process never ran, or left no session to go on with;
    /// `false` when it can be resumed.
    pub(super) async fn start_never_started(
        &self,
        item: &InterruptedRun,
        task: Option<&Task>,
        report: &mut RecoveryReport,
        later: &mut Vec<Later>,
    ) -> bool {
        let run = &item.run.run;
        let never_ran = item.was == RunState::Queued || self.session_unknown(item);
        if !never_ran || self.was_idle(&run.id, item.was) {
            return false;
        }
        let brief = task
            .map(|t| task_brief(&t.title, &t.brief, &t.acceptance))
            .unwrap_or_default();
        let mut req = StartRunRequest::new(
            run.task_id.as_deref().unwrap_or_default(),
            run.role,
            brief.clone(),
            run.model.clone(),
        );
        req.task_id.clone_from(&run.task_id);
        req.purpose = run.purpose;
        req.effort.clone_from(&run.effort);
        // It was to go on in an earlier run's session, which is still there.
        req.resume = run.resumed_from.clone().map(|from| Resume {
            from,
            note: Some(RESUME_NOTE_LOSSY.to_owned()),
        });
        let left = self.left_unread(run, false).await;
        match self.prepare(req, "system", None).await {
            Ok(prepared) => {
                let next = prepared.run.clone();
                tracing::info!(
                    from = run.id,
                    to = next.id,
                    "run that never started is started again"
                );
                if run.role == RunRole::Leader {
                    self.reroute_leader(&run.id, &next.id);
                }
                self.queue(&next.id, left);
                report.resumed.push(next.id);
                later.push(Later {
                    prepared,
                    again: Again::new(brief, RESUME_NOTE_LOSSY.to_owned()),
                    was: item.was,
                });
            }
            Err(e) => {
                tracing::error!(run_id = run.id, error = %e, "could not start a run again");
                let what = format!(
                    "The Quoll daemon stopped before run {} began, and starting it again failed",
                    run.id
                );
                self.could_not_start(run, item.was, false, &what, &e);
                report.asked.push(run.id.clone());
                self.hand_back(&run.id, left);
            }
        }
        self.passed_on(&run.id);
        true
    }
}
