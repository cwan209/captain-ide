//! Carrying a trial over a daemon restart. Every variant that had not ended was failed, also one
//! whose worker was done and paid for, and one that had not begun (exploratory D18 and C6, 12/23).
//! Only a turn that was cut makes numbers that do not compare. So work that ended is in
//! `trials-in-flight.json` until its variant's numbers are in the database.

use std::sync::Arc;

use captain_core::domains::trials::{TrialFull, TrialListParams, TrialVariantRow};
use captain_core::{RunRole, TrialCommands, TrialOutcome, TrialState};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::numbers::variant_place;
use super::{Trials, changed_while_judged};
use crate::domains::trials::start::variant_brief;
use crate::domains::trials::{Live, Phase};
use crate::runtime::Phase as DaemonPhase;

/// A variant whose worker ended its turn, as the next daemon needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoneWork {
    /// The worker's run.
    pub run: String,
    pub tool_calls: i64,
    /// What the worker left uncommitted is on its branch. What lies there after that comes from the
    /// verify commands.
    #[serde(default)]
    pub collected: bool,
    /// The worktree before the verifier started.
    #[serde(default)]
    pub before: Option<String>,
}

fn key(trial_id: &str, k: i64) -> String {
    format!("{trial_id}/{k}")
}

fn unended(row: &TrialVariantRow) -> bool {
    matches!(row.outcome, TrialOutcome::Running | TrialOutcome::Asked)
}

impl Trials {
    pub(super) fn save_done(&self, trial_id: &str, k: i64, work: DoneWork) {
        self.done_work.update(|m| {
            m.insert(key(trial_id, k), work);
        });
    }

    pub(super) fn change_done(&self, trial_id: &str, k: i64, f: impl FnOnce(&mut DoneWork)) {
        self.done_work.update(|m| {
            if let Some(w) = m.get_mut(&key(trial_id, k)) {
                f(w);
            }
        });
    }

    pub(super) fn done_work_of(&self, trial_id: &str, k: i64) -> Option<DoneWork> {
        self.done_work.get(&key(trial_id, k))
    }

    pub(super) fn drop_done(&self, trial_id: &str, k: i64) {
        self.done_work.update(|m| {
            m.remove(&key(trial_id, k));
        });
    }

    /// The daemon is going: what fails now fails because of that, and the next one does it.
    pub(super) fn leaves_it(&self) -> bool {
        self.rt.shutdown.is_cancelled()
    }

    /// At startup: work that was done is judged, a variant that had not begun begins, and one cut in
    /// the middle ends as failed.
    pub(crate) async fn recover(self: &Arc<Self>) -> Result<(), CaptainError> {
        let saved = self.done_work.load();
        let running = self.store.query(|c| {
            c.trial_list(&TrialListParams {
                task_id: None,
                state: Some(TrialState::Running),
            })
        })?;
        let mut kept = Vec::new();
        let mut waiting = Vec::new();
        for full in &running {
            let id = &full.trial.id;
            for row in full.variants.iter().filter(|v| unended(v)) {
                let k = row.variant;
                let runs = self.runs_of(full, k, RunRole::Worker);
                let done = saved
                    .get(&key(id, k))
                    .filter(|w| runs.last().is_some_and(|r| r.id == w.run));
                if let Some(work) = done {
                    self.take_up(id, k, work);
                    kept.push(key(id, k));
                    waiting.push((id.clone(), k));
                } else if runs.iter().all(|r| r.started_at.is_none()) {
                    waiting.push((id.clone(), k));
                } else {
                    self.end_cut(full, row).await?;
                }
            }
        }
        self.done_work.update(|m| m.retain(|k, _| kept.contains(k)));
        self.go_on_when_ready(waiting);
        Ok(())
    }

    async fn end_cut(&self, full: &TrialFull, row: &TrialVariantRow) -> Result<(), CaptainError> {
        if let Some(r) = &row.run_id {
            self.stop_quietly(r).await;
        }
        self.end_variant_with(
            &full.trial.id,
            row.variant,
            TrialOutcome::Failed,
            TrialCommands::None,
            None,
            Some("Captain restarted while this variant ran".into()),
        )
        .await
    }

    /// From now on, so that a stop of the trial finds it.
    fn take_up(&self, trial_id: &str, k: i64, work: &DoneWork) {
        let key = (trial_id.to_owned(), k);
        let mut st = self.lock();
        st.by_run.insert(work.run.clone(), key.clone());
        st.variants.insert(
            key,
            Live {
                phase: Phase::Collecting {
                    run: work.run.clone(),
                },
                tool_calls: work.tool_calls,
                budget_hit: false,
                asked: false,
                error: None,
            },
        );
    }

    /// Runs can only start once the daemon is up.
    fn go_on_when_ready(self: &Arc<Self>, waiting: Vec<(String, i64)>) {
        if waiting.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let mut phase = me.rt.watch_phase();
            let _ = phase.wait_for(|p| *p != DaemonPhase::Starting).await;
            for (trial_id, k) in waiting {
                if me.leaves_it() {
                    return;
                }
                if let Err(e) = me.go_on(&trial_id, k).await {
                    tracing::error!(trial = trial_id, variant = k, error = %e, "could not carry on a trial variant after a restart");
                }
            }
        });
    }

    async fn go_on(self: &Arc<Self>, trial_id: &str, k: i64) -> Result<(), CaptainError> {
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?;
        // Stopped by the person since.
        if full.trial.state != TrialState::Running || !unended(row) {
            return Ok(());
        }
        let Some(work) = self.done_work_of(trial_id, k) else {
            tracing::info!(
                trial = trial_id,
                variant = k,
                "starting a variant the restart came before"
            );
            let brief = variant_brief(&full.brief_snapshot);
            self.start_variant(&full, row, &brief).await;
            return Ok(());
        };
        tracing::info!(
            trial = trial_id,
            variant = k,
            "judging a variant that was done before the restart"
        );
        if let Some(before) = &work.before {
            // Its verifier was cut: whatever it changed must not count as the worker's.
            let place = variant_place(&full, row);
            let undo = self
                .worktrees
                .undo(&place, &full.trial.task_id, before)
                .await
                .unwrap_or_default();
            if !undo.done {
                let why = Some(changed_while_judged(undo.kept.as_ref()));
                return self
                    .end_variant_with(
                        trial_id,
                        k,
                        TrialOutcome::Finished,
                        TrialCommands::None,
                        None,
                        why,
                    )
                    .await;
            }
        }
        // Each on its own: the verify commands can take minutes.
        self.collect_later((trial_id.to_owned(), k), work.run);
        Ok(())
    }
}
