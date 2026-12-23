//! `trial.pick` (§21.3, §21.6): the chosen variant's work becomes the task's own; the others'
//! worktrees go once that is recorded and their branches 7 days later ([`super::cleanup`]). Choosing is always an
//! explicit act with a reason, and the person may change it (re-pick) while the other branches
//! are still there.

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};

use crate::domains::git::Worktrees;
use crate::domains::git::worktrees::EnsuredWorktree;

/// What pick needs to know of a trial, read from core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialPlace {
    pub id: String,
    pub task_id: String,
    pub state: String,
    pub base_sha: String,
    pub picked_variant: Option<i64>,
    pub variants: Vec<VariantPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantPlace {
    pub variant: i64,
    pub branch: String,
    pub worktree_path: String,
}

fn conflict(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

/// Whether a trial in this state can be picked from: every variant has ended (`done`, or
/// `stopped` with what the stopped ones left), or it was picked before.
#[must_use]
pub fn pickable(state: &str) -> bool {
    matches!(state, "done" | "stopped" | "picked")
}

/// The git side of a pick, before core records it. Safe to repeat: a pick that went through in
/// git but not in core is found done the second time.
pub async fn apply(
    wt: &Worktrees,
    trial: &TrialPlace,
    variant: i64,
) -> Result<EnsuredWorktree, CaptainError> {
    if !pickable(&trial.state) {
        return Err(conflict(format!(
            "trial {} is {}: wait for it to finish or stop it first",
            trial.id, trial.state
        ))
        .with_hint(format!(
            "capi wait --any {}:done, or capi eval stop {}",
            trial.id, trial.id
        )));
    }
    let Some(chosen) = trial.variants.iter().find(|v| v.variant == variant) else {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            format!(
                "trial {} has no variant {variant} (it has {})",
                trial.id,
                trial
                    .variants
                    .iter()
                    .map(|v| v.variant.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    };
    if let Some(prev) = trial.picked_variant
        && prev != variant
    {
        let back = trial
            .variants
            .iter()
            .find(|v| v.variant == prev)
            .ok_or_else(|| {
                conflict(format!("trial {} lost its picked variant {prev}", trial.id))
            })?;
        // The earlier variant has its branch back and this one is in its place: a pick cut off
        // before it was recorded, which `adopt_variant` completes.
        let gone_back = wt
            .variant_exists(&trial.task_id, &back.branch)
            .await
            .is_ok();
        if !(gone_back && wt.is_half_adopted(&trial.task_id, &chosen.branch).await?) {
            // Before the earlier pick is given back: a refused pick changes nothing.
            wt.variant_exists(&trial.task_id, &chosen.branch).await?;
            wt.release_to_variant(&trial.task_id, &back.branch).await?;
        }
    }
    let from = Path::new(&chosen.worktree_path);
    if wt.is_worktree(from).await {
        wt.settle_variant(&trial.task_id, from, &chosen.branch, &trial.base_sha)
            .await?;
    }
    wt.adopt_variant(&trial.task_id, from, &chosen.branch, &trial.base_sha)
        .await
}

/// After the pick is recorded: the other variants' directories go, since nobody works in them again
/// and they hold disk. What is uncommitted there goes onto the variant's branch first, which stays
/// 7 days; a refused pick used to have deleted it already (exploratory P21, 12/22: 946 lines). A
/// directory whose work a commit cannot hold stays.
pub async fn clear_others(wt: &Worktrees, trial: &TrialPlace, picked: Option<i64>) {
    for v in trial.variants.iter().filter(|v| Some(v.variant) != picked) {
        let p = Path::new(&v.worktree_path);
        if !wt.is_worktree(p).await {
            continue;
        }
        let done = match wt.keep_on_own_branch(p, &v.branch, &trial.base_sha).await {
            Ok(true) => wt.remove(p, true).await,
            Ok(false) => {
                tracing::warn!(trial = %trial.id, variant = v.variant, path = %p.display(), "variant worktree kept: its work does not fit on its branch");
                continue;
            }
            Err(e) => Err(e),
        };
        if let Err(e) = done {
            tracing::warn!(trial = %trial.id, variant = v.variant, error = %e, "variant worktree not removed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ended_trials_are_pickable() {
        assert!(pickable("done"));
        assert!(pickable("stopped"));
        assert!(pickable("picked"));
        assert!(!pickable("running"));
    }
}
