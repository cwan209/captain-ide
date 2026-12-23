//! A trial variant cut by a daemon restart. Only the trials domain knows whether its work was
//! already over and what it may spend, so recovery sets the run aside and that domain asks for it.

use captain_adapters::RunPolicy;
use captain_core::{Run, RunRole, RunState};
use captain_protocol::CaptainError;

use super::{InterruptedRun, RESUME_NOTE_LOSSLESS, RESUME_NOTE_LOSSY, Runs, lock, run_trial};
use crate::run_control::{Resume, StartRunRequest};

impl Runs {
    /// True when the run is a variant's, or its verifier's: those are not for [`Runs::recover`].
    pub(super) fn set_variant_aside(&self, item: &InterruptedRun) -> bool {
        let run = &item.run.run;
        if run.trial_id.is_none() {
            return false;
        }
        if run.role == RunRole::Worker {
            lock(&self.st).cut_variants.insert(run.id.clone(), item.was);
        }
        true
    }

    /// Goes on with the session of a variant's worker that the last daemon's end cut off.
    pub async fn resume_variant(
        &self,
        run_id: &str,
        policy: RunPolicy,
    ) -> Result<Run, CaptainError> {
        // Unknown when an earlier daemon was stopped again before it got here.
        let was = lock(&self.st)
            .cut_variants
            .remove(run_id)
            .unwrap_or(RunState::Working);
        let run = self.get(run_id)?;
        let left = self.left_unread(&run, was == RunState::Idle).await;
        // Waiting for an answer, or with one on its way, it needs no other word to go on.
        let idle = self.was_idle(&run.id, was) && !self.had_background_work(&run.id);
        let note = if idle && (!left.is_empty() || self.waits_for_word(&run)) {
            ""
        } else if idle {
            RESUME_NOTE_LOSSLESS
        } else {
            RESUME_NOTE_LOSSY
        };
        let req = StartRunRequest {
            effort: run.effort.clone(),
            cwd: Some(run.cwd.clone()),
            policy: Some(policy),
            resume: Some(Resume {
                from: run.id.clone(),
                note: Some(note.to_owned()),
            }),
            headless: true,
            trial: run_trial(run.trial_id.as_ref(), run.variant),
            ..StartRunRequest::new(
                run.task_id.as_deref().unwrap_or_default(),
                run.role,
                String::new(),
                run.model.clone(),
            )
        };
        let p = self.prepare(req, "system", None).await?;
        let id = p.run.id.clone();
        self.queue(&id, left);
        self.passed_on(&run.id);
        self.enter_gate(&id).await;
        let launched = self.launch(p, true).await;
        if launched.is_ok() {
            tracing::info!(from = run.id, to = id, %was, "trial variant resumed after daemon restart");
        }
        launched
    }
}
