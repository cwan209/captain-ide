//! `trial.pick` (§21.3, §21.6): the chosen variant's work becomes the task's own; the others'
//! worktrees go at once and their branches 7 days later ([`super::cleanup`]). Choosing is always an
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
        wt.release_to_variant(&trial.task_id, &back.branch).await?;
    }
    for v in &trial.variants {
        let p = Path::new(&v.worktree_path);
        if wt.is_worktree(p).await {
            wt.settle_variant(&trial.task_id, p, &v.branch, &trial.base_sha)
                .await?;
        }
    }
    // The others' directories go now: nobody works in them again, and they hold disk. A failure
    // here only leaves a directory for the orphan scan; the pick itself goes on.
    for v in trial.variants.iter().filter(|v| v.variant != variant) {
        let p = Path::new(&v.worktree_path);
        if wt.is_worktree(p).await
            && let Err(e) = wt.remove(p, true).await
        {
            tracing::warn!(trial = %trial.id, variant = v.variant, error = %e, "variant worktree not removed");
        }
    }
    wt.adopt_variant(
        &trial.task_id,
        Path::new(&chosen.worktree_path),
        &chosen.branch,
        &trial.base_sha,
    )
    .await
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
