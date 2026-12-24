//! The one verifier model of a trial: it judges a finished variant in the variant's own worktree,
//! and its verdict is the variant's, never the task's.

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::runs::RunTrial;
use captain_core::domains::trials::{TrialFull, TrialVariantRow};
use captain_core::{
    Run, RunRole, TrialCommands, TrialOutcome, Verdict, VerdictResult, VerdictStage,
};
use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use serde::{Deserialize, Serialize};

use super::super::{Phase, Trials};
use super::numbers::variant_place;
use crate::domains::git::worktrees::Kept;
use crate::domains::verify::service::{RecordParams, verifier_policy};
use crate::run_control::StartRunRequest;

/// A verifier's answer for one variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub summary: String,
}

impl Judged {
    pub(super) fn unchecked(why: &str) -> Self {
        Self {
            result: VerdictResult::Fail,
            passed: None,
            total: None,
            summary: format!("Nothing was checked: {why}"),
        }
    }
}

/// Why a verdict is not taken. On a slow machine a verifier can be done before its start is: told
/// that the variant "already has a verdict", it left without one (exploratory HS111, 12/24).
fn refusal(has_seat: bool, phase: Option<&Phase>) -> CaptainError {
    let (says, hint) = if !has_seat && matches!(phase, Some(Phase::Collecting { .. })) {
        (
            "this verification is still being set up",
            "nothing was recorded: run the same command again in a few seconds",
        )
    } else {
        (
            "this trial variant already has a verdict",
            "record one verdict per verification",
        )
    };
    CaptainError::new(ErrorCode::Conflict, says).with_hint(hint)
}

impl Trials {
    /// The trial's one verifier model judges the variant's worktree, not told which model did it.
    pub(super) async fn start_verifier(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        worker_run: &str,
        commands_result: TrialCommands,
        commands: &[String],
    ) -> Result<(), CaptainError> {
        let k = row.variant;
        let trial_id = full.trial.id.clone();
        let before = self.worktrees.state(Path::new(&row.worktree_path)).await?;
        if self.is_closing(&trial_id) {
            return Ok(());
        }
        let version = RunTrial {
            trial_id: trial_id.clone(),
            variant: k,
        };
        let brief = self.version_brief(full, &version, commands)?;
        let mut req = StartRunRequest::new(
            &full.trial.task_id,
            RunRole::Verifier,
            brief,
            full.trial.verifier_model.clone(),
        );
        req.cwd = Some(row.worktree_path.clone());
        req.policy = Some(verifier_policy());
        req.trial = Some(version);
        match self.rt.run_control().start_run(req, "system").await {
            Ok(v) => {
                if self.started_too_late(&trial_id, &v.id).await {
                    return Ok(());
                }
                self.save_judging(&trial_id, k, commands_result, &before);
                {
                    let mut st = self.lock();
                    st.by_run.insert(v.id.clone(), (trial_id.clone(), k));
                    if let Some(live) = st.variants.get_mut(&(trial_id.clone(), k)) {
                        // What the worker got over is no reason for a verifier without a verdict.
                        live.error = None;
                        live.phase = Phase::Judging {
                            run: worker_run.to_owned(),
                            verifier: v.id.clone(),
                            commands: commands_result,
                            before,
                            verdict: None,
                        };
                    }
                }
                if let Ok(now) = self.store.query(|c| c.run_get(&v.id)).map(|g| g.run) {
                    self.on_run_changed(&now);
                }
                Ok(())
            }
            Err(e) => {
                let judged = Judged {
                    result: VerdictResult::Fail,
                    passed: None,
                    total: None,
                    summary: format!("the verifier could not start: {e}"),
                };
                // No verdict is not a failing verdict: keep the result empty, the reason in it.
                self.end_variant_with(
                    &trial_id,
                    k,
                    TrialOutcome::Finished,
                    commands_result,
                    None,
                    Some(judged.summary),
                )
                .await
            }
        }
    }

    /// verdict.record from a trial's verifier: the verdict is the variant's, never the task's.
    /// `None` when the run is not a trial verifier (the verify domain handles it).
    pub fn record_verdict(
        &self,
        run: &Run,
        p: &RecordParams,
    ) -> Option<Result<Verdict, CaptainError>> {
        run.trial_id.as_ref()?;
        if let Err(e) = self.check_total(run, p.total) {
            return Some(Err(e));
        }
        let key = self.lock().by_run.get(&run.id).cloned();
        let judged = Judged {
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
        };
        let has_seat = key.is_some();
        let accepted = key.is_some_and(|key| {
            self.save_verdict(&key.0, key.1, &judged);
            let mut st = self.lock();
            match st.variants.get_mut(&key).map(|l| &mut l.phase) {
                Some(Phase::Judging {
                    verifier, verdict, ..
                }) if *verifier == run.id && verdict.is_none() => {
                    *verdict = Some(judged);
                    true
                }
                _ => false,
            }
        });
        if !accepted {
            let variant = run.trial_id.clone().zip(run.variant);
            let st = self.lock();
            let phase = variant.and_then(|v| st.variants.get(&v)).map(|l| &l.phase);
            return Some(Err(refusal(has_seat, phase)));
        }
        Some(Ok(Verdict {
            id: Id::new(IdKind::Verdict).as_str().to_owned(),
            task_id: run.task_id.clone().unwrap_or_default(),
            run_id: None,
            verifier_run_id: Some(run.id.clone()),
            stage: VerdictStage::Verifier,
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
            created_at: self.rt.clock.now_iso(),
        }))
    }

    /// Call after `record_verdict` accepted one: the verifier is done.
    pub fn after_verdict(self: &Arc<Self>, run_id: &str) {
        self.judged(run_id);
    }

    /// The verifier answered or went quiet: check it left the worktree alone, then record.
    pub(super) fn judged(self: &Arc<Self>, verifier_run: &str) {
        let taken = {
            let mut st = self.lock();
            let Some(key) = st.by_run.get(verifier_run).cloned() else {
                return;
            };
            let Some(live) = st.variants.get_mut(&key) else {
                return;
            };
            match std::mem::replace(
                &mut live.phase,
                Phase::Collecting {
                    run: verifier_run.to_owned(),
                },
            ) {
                Phase::Judging {
                    verifier,
                    commands,
                    before,
                    verdict,
                    ..
                } if verifier == verifier_run => {
                    Some((key, commands, before, verdict, live.error.clone()))
                }
                other => {
                    live.phase = other;
                    None
                }
            }
        };
        let Some(((trial_id, k), commands, before, verdict, error)) = taken else {
            return;
        };
        let me = Arc::clone(self);
        let verifier_run = verifier_run.to_owned();
        tokio::spawn(async move {
            // Mid-turn after its verdict: let it finish the turn and exit on its own (exit 0, cost
            // reported); one that lingers is interrupted, which still reports its cost.
            me.settle(&verifier_run).await;
            me.wind_down(&verifier_run).await;
            me.stop_quietly(&verifier_run).await;
            let res = me
                .record_judged(&trial_id, k, commands, &before, verdict, error)
                .await;
            if let Err(err) = res {
                tracing::error!(trial = trial_id, variant = k, error = %err, "could not record a trial variant");
                me.not_judged(&(trial_id, k), TrialOutcome::Finished, commands, &err)
                    .await;
            }
        });
    }

    pub(super) async fn record_judged(
        self: &Arc<Self>,
        trial_id: &str,
        k: i64,
        commands: TrialCommands,
        before: &str,
        verdict: Option<Judged>,
        error: Option<String>,
    ) -> Result<(), CaptainError> {
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?;
        let finished = TrialOutcome::Finished;
        if self.worktrees.state(Path::new(&row.worktree_path)).await? != before {
            // The variant's diff is what the person compares, so the change must go; it may be
            // their own, so it is kept.
            let undo = self
                .worktrees
                .undo(&variant_place(&full, row), &full.trial.task_id, before)
                .await
                .unwrap_or_default();
            tracing::warn!(
                trial = trial_id,
                variant = k,
                restored = undo.done,
                "a variant's worktree changed while it was judged; its verdict is void"
            );
            let why = Some(changed_while_judged(undo.kept.as_ref()));
            return self
                .end_variant_with(trial_id, k, finished, commands, None, why)
                .await;
        }
        if verdict.is_some() {
            return self
                .end_variant(trial_id, k, finished, commands, verdict)
                .await;
        }
        if error.is_none() && self.verify_again(&full, row, commands).await? {
            return Ok(());
        }
        let why = error.map_or_else(
            || "the verifier ended without a verdict".to_owned(),
            |e| format!("the verifier ended without a verdict: {e}"),
        );
        self.end_variant_with(trial_id, k, finished, commands, None, Some(why))
            .await
    }
}

pub(super) fn changed_while_judged(kept: Option<&Kept>) -> String {
    let kept = kept.map_or_else(String::new, |k| {
        format!("; what was undone is on branch {}", k.branch)
    });
    format!("the worktree changed while it was judged; the verdict was thrown away{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verifier_without_its_seat_yet_is_told_to_try_again() {
        let being_set_up = Phase::Collecting { run: "r_1".into() };
        let hint = |e: CaptainError| e.body.hint.unwrap_or_default();
        assert!(hint(refusal(false, Some(&being_set_up))).contains("again in a few seconds"));
        for (has_seat, phase) in [(true, Some(&being_set_up)), (false, None)] {
            assert!(hint(refusal(has_seat, phase)).contains("one verdict"));
        }
    }
}
