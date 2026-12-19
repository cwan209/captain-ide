//! Trial cleanup (§21.6, §5.9): an unpicked variant's branch is kept 7 days after the pick, so the
//! person can still change their mind or look at it, then deleted. A task delete takes every
//! variant's worktree and branch with it.

use crate::domains::git::Worktrees;
use crate::domains::git::worktrees::is_trial_branch;

/// How long an unpicked variant's branch outlives the pick.
pub const KEEP_UNPICKED_MS: i64 = 7 * 24 * 3600 * 1000;

/// A picked trial's branches that were not picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unpicked {
    pub trial_id: String,
    pub repo: String,
    pub picked_at_ms: i64,
    pub branches: Vec<String>,
}

/// The ones whose 7 days are over.
#[must_use]
pub fn due(all: Vec<Unpicked>, now_ms: i64) -> Vec<Unpicked> {
    all.into_iter()
        .filter(|u| now_ms - u.picked_at_ms >= KEEP_UNPICKED_MS)
        .collect()
}

/// Delete the branches of `due` trials; returns how many were deleted. Only trial branches: a
/// corrupt row must never take a task's own branch.
pub async fn delete_branches(wt: &Worktrees, due: &[Unpicked]) -> usize {
    let mut n = 0;
    for u in due {
        for b in u.branches.iter().filter(|b| is_trial_branch(b)) {
            let target = crate::domains::git::branch_target(Some(&u.repo), b);
            match wt.delete_branch(&target).await {
                Ok(()) => n += 1,
                Err(e) => {
                    tracing::warn!(trial = %u.trial_id, branch = %b, error = %e, "trial branch not deleted");
                }
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_wait_seven_days() {
        let u = |at| Unpicked {
            trial_id: "tr_1".into(),
            repo: "/r".into(),
            picked_at_ms: at,
            branches: vec!["captain/t_1-try-2".into()],
        };
        let now = 100 * KEEP_UNPICKED_MS;
        let d = due(
            vec![u(now - KEEP_UNPICKED_MS), u(now - KEEP_UNPICKED_MS + 1)],
            now,
        );
        assert_eq!(d.len(), 1);
    }
}
