//! One `trial.pick` from its checks to the task carrying on from it, and finishing one the daemon
//! was stopped in the middle of. That used to leave the variant's directory moved with the trial
//! not knowing: picking again was refused, and a card offered the command that deletes the code
//! (exploratory P29, 12/22). So a pick is in `pick-in-flight.json` from before its first change until the
//! task carries on from it, and the next daemon finishes what is still in there. Every step can be
//! done again: `Worktrees::adopt_variant` goes on from where git stands.

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::trials::{PickParams, TrialFull};
use captain_core::{TaskIntent, TrialState};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::carry_on::{carry_on, did_not_carry_on, pick_cut_off, refuse_moved_on, refuse_own_work};
use super::pick;
use super::service::{PickOut, TrialPicks, place_of, validation};
use crate::domain::Call;

/// One pick as the next daemon needs it, under its task's id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedPick {
    pub trial_id: String,
    pub variant: i64,
    pub reason: String,
    /// Who picked: the events name them, not the daemon.
    pub actor: String,
}

impl SavedPick {
    pub fn params(&self) -> PickParams {
        PickParams {
            trial_id: self.trial_id.clone(),
            variant: self.variant,
            reason: self.reason.clone(),
        }
    }

    /// The trial already says so: only what follows the record is left to do.
    pub fn is_recorded(&self, full: &TrialFull) -> bool {
        full.trial.picked_variant == Some(self.variant)
            && full.trial.pick_reason.as_deref() == Some(self.reason.as_str())
    }
}

impl TrialPicks {
    /// Whether the variant can be picked now; changes nothing.
    pub(super) async fn check(&self, full: &TrialFull, variant: i64) -> Result<(), CaptainError> {
        if full.variant(variant).is_some_and(|v| v.run_id.is_none()) {
            return Err(validation(format!("variant {variant} never ran")));
        }
        let live = self.store.query(|c| {
            c.run_list(&captain_core::domains::runs::RunListParams {
                task_id: Some(full.trial.task_id.clone()),
                live: Some(true),
                ..Default::default()
            })
        })?;
        if let Some(r) = live.items.first() {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "task {} has a live run ({}); a pick would move its worktree under it",
                    full.trial.task_id, r.id
                ),
            ));
        }
        refuse_moved_on(&self.store, &self.worktrees, full).await?;
        refuse_own_work(&self.store, &self.worktrees, full, variant).await?;
        self.refuse_empty(full, variant).await
    }

    /// A variant stopped before it wrote anything could be picked, and the task then said it used
    /// that version (real eval, 12/22).
    async fn refuse_empty(&self, full: &TrialFull, variant: i64) -> Result<(), CaptainError> {
        let Some(v) = full.variant(variant) else {
            return Ok(()); // `pick::apply` says so.
        };
        if full.trial.picked_variant == Some(variant) {
            return Ok(());
        }
        let (dir, base) = (Path::new(&v.worktree_path), &full.trial.base_sha);
        let task = &full.trial.task_id;
        if !self
            .worktrees
            .variant_is_empty(task, dir, &v.branch, base)
            .await?
        {
            return Ok(());
        }
        Err(CaptainError::new(
            ErrorCode::Conflict,
            format!("variant {variant} changed no files, so there is nothing to pick"),
        )
        .with_hint(format!(
            "pick another variant, or start an ordinary worker: capi run start {task}"
        )))
    }

    /// The directories of the task's earlier trials, which nobody picked from: they stayed for
    /// good (real eval, 12/22). Their branches stay, so such a variant can still be compared.
    async fn clear_earlier(&self, full: &TrialFull) {
        let all = match self.store.query(|c| c.trials_of_task(&full.trial.task_id)) {
            Ok(all) => all,
            Err(e) => {
                tracing::warn!(trial = full.trial.id, error = %e, "could not list the task's earlier trials");
                return;
            }
        };
        for t in all
            .iter()
            .filter(|t| t.trial.id < full.trial.id && t.trial.state != TrialState::Running)
        {
            pick::clear_others(&self.worktrees, &place_of(t), t.trial.picked_variant).await;
        }
    }

    /// The pick itself: git, the record, then the task carries on. Also goes on from a pick an
    /// earlier daemon was stopped in.
    pub(super) async fn go(
        &self,
        full: &TrialFull,
        pick: &SavedPick,
        call: Option<&Call>,
    ) -> Result<PickOut, CaptainError> {
        let (trial, branch) = if pick.is_recorded(full) {
            (
                full.trial.clone(),
                self.worktrees.branch_of(&full.trial.task_id),
            )
        } else {
            let place = place_of(full);
            let w = pick::apply(&self.worktrees, &place, pick.variant).await?;
            let p = pick.params();
            let out = match call {
                Some(call) => self.store.command(call, |c, ctx| c.trial_pick(ctx, &p)),
                None => self
                    .store
                    .command_as(&pick.actor, |c, ctx| c.trial_pick(ctx, &p)),
            }?;
            (out.trial.trial, w.branch)
        };
        // The pick stands even if the task can't move on; the person is told, not only the log.
        let carried = carry_on(&self.store, &self.worktrees, full, pick.variant).await;
        if let Ok(TaskIntent::Verify) = carried {
            self.check_again(&full.trial.task_id);
        }
        if let Err(e) = carried {
            tracing::warn!(trial = full.trial.id, error = %e, "the task did not carry on from its pick");
            did_not_carry_on(
                &self.store,
                &full.trial.task_id,
                &full.trial.id,
                pick.variant,
                &e,
            );
        }
        pick::clear_others(&self.worktrees, &place_of(full), Some(pick.variant)).await;
        self.clear_earlier(full).await;
        Ok(PickOut { trial, branch })
    }

    /// Not waited for: the commands before the verifier can take minutes.
    fn check_again(&self, task_id: &str) {
        let Some(verify) = self.verify.get().map(Arc::clone) else {
            return;
        };
        let task_id = task_id.to_owned();
        tokio::spawn(async move {
            if let Err(e) = verify.verify_or_tell(&task_id, "trial pick").await {
                tracing::warn!(task_id, error = %e, "the picked work could not be verified again");
            }
        });
    }

    /// Before the scheduler starts: it would put a worker on a picked task that is still todo.
    pub(super) async fn finish_cut_off(&self) {
        for (task_id, pick) in self.saved.load() {
            self.finish(&task_id, &pick).await;
        }
    }

    async fn finish(&self, task_id: &str, pick: &SavedPick) {
        let _held = self.picking.lock().await;
        let res: Result<(), CaptainError> = async {
            let full = self.store.query(|c| c.trial_get(&pick.trial_id))?;
            if !pick.is_recorded(&full) {
                self.check(&full, pick.variant).await?;
            }
            self.go(&full, pick, None).await.map(|_| ())
        }
        .await;
        match res {
            Ok(()) => {
                tracing::info!(
                    task_id,
                    variant = pick.variant,
                    "a pick cut off by a stop is done"
                );
            }
            Err(e) => {
                tracing::warn!(task_id, variant = pick.variant, error = %e, "a pick cut off by a stop could not be finished");
                pick_cut_off(&self.store, task_id, &pick.trial_id, pick.variant, &e);
            }
        }
        self.over(task_id);
    }

    /// A stop refuses git and every write, so what comes after the pick's record may not have
    /// happened: the next daemon goes through it again (exploratory C9, 12/23: the other variants'
    /// directories stayed for good).
    pub(super) fn over(&self, task_id: &str) {
        if !self.rt.shutdown.is_cancelled() {
            self.saved.forget(task_id);
        }
    }
}
