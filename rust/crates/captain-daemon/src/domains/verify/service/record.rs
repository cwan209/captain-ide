//! verdict.record.

use super::{Flight, RecordParams, Verify, findings, person};
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{RunRole, Verdict, VerdictStage};
use captain_protocol::{CaptainError, ErrorCode};

impl Verify {
    /// verdict.record by the verifier itself (perm: own run), or by a tree's leader on the subtask
    /// Captain asked it to check (1.33.0).
    pub fn record_from_verifier(
        &self,
        run_id: &str,
        p: &RecordParams,
    ) -> Result<Verdict, CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        if run.trial_id.is_some() && run.role == RunRole::Verifier {
            let Some(trials) = self.trials.get() else {
                return Err(CaptainError::new(
                    ErrorCode::DaemonUnavailable,
                    "trials are not running",
                ));
            };
            let out = trials.record_verdict(&run, p).unwrap_or_else(|| {
                Err(CaptainError::new(ErrorCode::Internal, "not a trial run"))
            })?;
            trials.after_verdict(&run.id);
            return Ok(out);
        }
        let named = p
            .task_id
            .as_ref()
            .map(|t| self.store.query(|c| c.task_get(t)).map(|g| g.task.task.id))
            .transpose()?;
        let judged = if run.role == RunRole::Leader {
            self.judged_by(&run.id)
        } else {
            run.task_id
                .clone()
                .filter(|_| run.role == RunRole::Verifier)
        };
        let Some(task_id) = judged.filter(|t| named.as_ref().is_none_or(|n| n == t)) else {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                if run.role == RunRole::Leader {
                    "verdict.record: Quoll has not asked you to check that subtask"
                } else {
                    "verdict.record is for verifier runs"
                },
            ));
        };
        let (open, no_seat_yet) = {
            let st = self.lock();
            match st.in_flight.get(&task_id) {
                Some(Flight::Panel(f)) => (
                    f.runs.contains(&run.id)
                        && !f.verdicts.contains_key(&run.id)
                        && !f.silent.contains(&run.id),
                    f.starting && !f.runs.contains(&run.id),
                ),
                _ => (false, false),
            }
        };
        // On a slow machine it can be done before its start is. "Already has a verdict" was wrong
        // then, and it left without one.
        if no_seat_yet {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                "this verification is still being set up",
            )
            .with_hint("nothing was recorded: run the same command again in a few seconds"));
        }
        if !open {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                "this verification already has a verdict",
            )
            .with_hint("record one verdict per verification"));
        }
        let (task, notes) = self
            .store
            .query(|c| Ok((c.task_get(&task_id)?.task.task, person::notes(c, &task_id)?)))?;
        findings::check_total(&task.acceptance, !notes.person.is_empty(), p.total)?;
        self.accounts_for_lessons(&task, p)?;
        self.accounts_for_decisions(&task, p)?;
        self.accounts_for_what_runs(&task, &run, p, &notes.person)?;
        self.accounts_for_what_is_cut_off(&run, p)?;
        self.accounts_for_what_can_go_wrong(&task, &run, p)?;
        self.record(&RecordVerdictParams {
            run_id: self.worker_of(&task_id)?.map(|w| w.id),
            task_id,
            verifier_run_id: Some(run.id),
            stage: VerdictStage::Verifier,
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
        })
    }

    pub(super) fn record(&self, p: &RecordVerdictParams) -> Result<Verdict, CaptainError> {
        Ok(self
            .store
            .command_as("system", |c, ctx| c.verdict_record(ctx, p))?
            .verdict)
    }
}
