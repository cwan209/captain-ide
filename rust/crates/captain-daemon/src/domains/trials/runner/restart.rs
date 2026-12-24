//! A daemon stop in the middle of a trial. It used to fail every variant that had not ended yet, also
//! one whose work was done and paid for (exploratory D18 and C6, 12/23: 19 of 19 stops). Now a
//! variant whose worker had finished is only verified again, and one still at work goes on.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::RunPolicy;
use captain_core::domains::trials::{TrialFull, TrialListParams, TrialVariantRow};
use captain_core::{Run, RunRole, RunState, TrialCommands, TrialOutcome, TrialState};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::pause::Pause;
use super::turn_end::Turn;
use super::{Judged, OVER_BUDGET_SHARE, changed_while_judged, cost_of, variant_place};
use crate::domains::runs::service::early_exit::never_worked;
use crate::domains::trials::start::variant_brief;
use crate::domains::trials::{Live, Phase, Trials, budget};
use crate::run_control::cut_off;
use crate::runtime;

/// A variant whose worker is done, in `trials-in-flight.json` until its row has the result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedVariant {
    run: String,
    /// The worker's state when its turn ended: what `classify` goes by.
    ended: RunState,
    tool_calls: i64,
    budget_hit: bool,
    error: Option<String>,
    judging: Option<SavedJudging>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedJudging {
    commands: TrialCommands,
    before: String,
    verdict: Option<Judged>,
}

const STARTED_OVER: &str = "Captain restarted while an earlier session worked on this, and that session is gone. Look at what it left here first (`git status`, `git log`), then go on from there.";

/// A resumed run that ended before its session was up.
pub(super) fn session_gone(run: &Run) -> bool {
    run.resumed_from.is_some() && never_worked(run)
}

fn entry(trial_id: &str, k: i64) -> String {
    format!("{trial_id}/{k}")
}

impl Trials {
    // ---- what the next daemon needs --------------------------------------------------------------

    pub(super) fn save_ended(&self, trial_id: &str, k: i64, run: &str, ended: RunState) {
        let Some(live) = self.lock().variants.get(&(trial_id.to_owned(), k)).cloned() else {
            return;
        };
        let saved = SavedVariant {
            run: run.to_owned(),
            ended,
            tool_calls: live.tool_calls,
            budget_hit: live.budget_hit,
            error: live.error,
            judging: None,
        };
        self.saved.set(&entry(trial_id, k), saved);
    }

    pub(super) fn save_judging(
        &self,
        trial_id: &str,
        k: i64,
        commands: TrialCommands,
        before: &str,
    ) {
        self.saved.update(|m| {
            if let Some(s) = m.get_mut(&entry(trial_id, k)) {
                s.judging = Some(SavedJudging {
                    commands,
                    before: before.to_owned(),
                    verdict: None,
                });
            }
        });
    }

    pub(super) fn save_verdict(&self, trial_id: &str, k: i64, judged: &Judged) {
        self.saved.update(|m| {
            if let Some(j) = m
                .get_mut(&entry(trial_id, k))
                .and_then(|s| s.judging.as_mut())
            {
                j.verdict = Some(judged.clone());
            }
        });
    }

    pub(super) fn forget_saved(&self, trial_id: &str, k: i64) {
        self.saved.forget(&entry(trial_id, k));
    }

    // ---- recovery --------------------------------------------------------------------------------

    /// At startup, after the runs domain's recovery. The variants go on once the daemon serves: an
    /// agent's first `capi` command fails before that.
    pub(crate) fn recover(self: &Arc<Self>) -> Result<(), CaptainError> {
        let mut saved = self.saved.load();
        let running = self.store.query(|c| {
            c.trial_list(&TrialListParams {
                task_id: None,
                state: Some(TrialState::Running),
            })
        })?;
        let mut open = Vec::new();
        let mut cancelled = false;
        for full in running {
            if self.task_cancelled(&full)? {
                cancelled = true;
                continue;
            }
            for row in full
                .variants
                .iter()
                .filter(|v| matches!(v.outcome, TrialOutcome::Running | TrialOutcome::Asked))
            {
                let was = saved.remove(&entry(&full.trial.id, row.variant));
                self.lock().variants.insert(
                    (full.trial.id.clone(), row.variant),
                    Live {
                        phase: Phase::Collecting {
                            run: row.run_id.clone().unwrap_or_default(),
                        },
                        tool_calls: was.as_ref().map_or(0, |s| s.tool_calls),
                        budget_hit: was.as_ref().is_some_and(|s| s.budget_hit),
                        asked: row.outcome == TrialOutcome::Asked,
                        error: was.as_ref().and_then(|s| s.error.clone()),
                        turn: Turn::default(),
                        pause: Pause::default(),
                    },
                );
                open.push((full.clone(), row.clone(), was));
            }
        }
        if cancelled {
            tokio::spawn(Arc::clone(self).stop_cancelled());
        }
        // Whatever is left belongs to trials that are over.
        self.saved
            .update(|m| m.retain(|k, _| !saved.contains_key(k)));
        for (full, row, was) in open {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                let mut phase = me.rt.watch_phase();
                let now = phase.wait_for(|p| *p != runtime::Phase::Starting).await;
                // Safe mode starts nothing; the next normal start goes on.
                let safe = now.is_ok_and(|p| *p == runtime::Phase::SafeMode);
                if safe || me.rt.shutdown.is_cancelled() {
                    return;
                }
                if let Err(e) = me.go_on(&full, &row, was).await {
                    tracing::error!(trial = full.trial.id, variant = row.variant, error = %e, "could not go on with a trial variant");
                }
            });
        }
        Ok(())
    }

    async fn go_on(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        saved: Option<SavedVariant>,
    ) -> Result<(), CaptainError> {
        let (id, k) = (full.trial.id.as_str(), row.variant);
        // The person stopped the trial meanwhile.
        if !self.lock().variants.contains_key(&(id.to_owned(), k)) {
            return Ok(());
        }
        let node = self.store.query(|c| c.task_get(&full.trial.task_id))?;
        if node.task.task.archived_at.is_some() {
            return self.not_gone_on(id, k, "its task is archived").await;
        }
        let workers = self.runs_of(full, k, RunRole::Worker);
        let Some(last) = workers.iter().rev().find(|r| r.started_at.is_some()) else {
            // Captain stopped before the worker was up: nothing was done or spent.
            let brief = variant_brief(&full.brief_snapshot);
            self.start_variant(full, row, &brief).await;
            return Ok(());
        };
        let saved = saved.filter(|s| s.run == last.id);
        // Without a note: an older daemon's trial. A verifier is started only on finished work.
        let done = saved.is_some()
            || last.state == RunState::Exited && last.exit_code == Some(0)
            || !self.runs_of(full, k, RunRole::Verifier).is_empty();
        if done {
            return self.check_again(full, row, &last.id, saved).await;
        }
        // Priced now, so that the resumed session's running total is not counted twice.
        self.estimate_unbilled(full, k);
        let spent = cost_of(&self.runs_of(full, k, RunRole::Worker));
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        if spent.is_some_and(|c| c >= cap * OVER_BUDGET_SHARE) {
            return self.collect(id, k, &last.id, RunState::Idle).await;
        }
        if let Some(live) = self.lock().variants.get_mut(&(id.to_owned(), k)) {
            live.tool_calls = self.report.get().map_or(0, |r| r.replies(last));
        }
        // The whole cap: Claude carries the session's spend on when it resumes one.
        let policy = RunPolicy {
            max_budget_usd: Some(cap),
            ..RunPolicy::default()
        };
        match self.rt.run_control().resume_variant(&last.id, policy).await {
            Ok(run) => {
                if !self.started_too_late(id, &run.id).await {
                    self.follow(id, k, &run);
                }
                Ok(())
            }
            Err(e) if cut_off(&e) || self.rt.shutdown.is_cancelled() => Ok(()),
            Err(e) => self.not_gone_on(id, k, &e.to_string()).await,
        }
    }

    /// Its session did not open again, as when Captain stopped before Claude had made one. Like any
    /// worker it then starts over from the brief, in the directory as it was left.
    pub(super) async fn start_over(
        self: &Arc<Self>,
        trial_id: &str,
        k: i64,
    ) -> Result<(), CaptainError> {
        if self.rt.shutdown.is_cancelled() {
            return Ok(());
        }
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?;
        let brief = format!("{}\n\n{STARTED_OVER}", variant_brief(&full.brief_snapshot));
        self.start_variant(&full, row, &brief).await;
        Ok(())
    }

    async fn not_gone_on(&self, id: &str, k: i64, why: &str) -> Result<(), CaptainError> {
        self.end_variant_with(
            id,
            k,
            TrialOutcome::Failed,
            TrialCommands::None,
            None,
            Some(format!(
                "Captain restarted while this variant ran, and it could not go on: {why}"
            )),
        )
        .await
    }

    /// The worker was done: a verdict that was in counts, else the work is checked from the start.
    async fn check_again(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        run: &str,
        saved: Option<SavedVariant>,
    ) -> Result<(), CaptainError> {
        let (id, k) = (full.trial.id.as_str(), row.variant);
        let ended = saved.as_ref().map_or(RunState::Idle, |s| s.ended);
        if let Some(j) = saved.and_then(|s| s.judging) {
            if j.verdict.is_some() {
                return self
                    .record_judged(id, k, j.commands, &j.before, j.verdict, None)
                    .await;
            }
            // What the cut verifier left there is not the variant's work.
            if self.worktrees.state(Path::new(&row.worktree_path)).await? != j.before {
                let undo = self
                    .worktrees
                    .undo(&variant_place(full, row), &full.trial.task_id, &j.before)
                    .await
                    .unwrap_or_default();
                if !undo.done {
                    let why = Some(changed_while_judged(undo.kept.as_ref()));
                    return self
                        .end_variant_with(id, k, TrialOutcome::Finished, j.commands, None, why)
                        .await;
                }
            }
        }
        tracing::info!(trial = id, variant = k, "verifying a trial variant again");
        self.collect(id, k, run, ended).await
    }
}
