//! A part of a plan only groups subtasks with PRs of their own (core `pr_units.rs`). Its branch
//! goes nowhere, so a conflict of that branch is one between two of those PRs. Taken as the part's
//! own, a worker was started on the group twice, which changed no PR, and its card stayed after both
//! PRs were merged (exploratory TQ78, 12/24).

use std::path::Path;

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::Integration;
use crate::domains::git::ship::again::delivered;
use crate::domains::git::worktrees::MergeProblem;

impl Integration {
    /// The conflict `p` as one of the subtask that has the PR; `p` when it is of no part. `None`:
    /// no PR of the part conflicts now.
    pub(super) async fn in_part(
        &self,
        p: &MergeProblem,
    ) -> Result<Option<MergeProblem>, CaptainError> {
        let units = self.store.query(|c| {
            let part = c.task_row(&p.task_id)?;
            Ok::<_, CaptainError>(if c.is_pr_part(&part)? {
                Some(c.pr_units_of(&part.id)?)
            } else {
                None
            })
        })?;
        let (Some(units), false) = (units, p.conflicts.is_empty()) else {
            return Ok(Some(p.clone()));
        };
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&p.task_id))? else {
            return Ok(None);
        };
        let repo = Path::new(&rec.repo);
        let into = format!("refs/heads/{}", p.into);
        for unit in units {
            let branch = self.worktrees.branch_of(&unit.id);
            if unit.archived_at.is_some()
                || unit.intent == TaskIntent::Cancelled
                || !self.worktrees.branch_exists(repo, &branch).await
                || delivered(&self.worktrees, repo, &branch).await?
            {
                continue;
            }
            let own = format!("refs/heads/{branch}");
            let tried = self
                .worktrees
                .merged_commit(repo, &into, &own, None, "try")
                .await?;
            if let Err(conflicts) = tried {
                if unit.intent != TaskIntent::Done {
                    self.worktrees.report_again(&p.task_id);
                    return Ok(None);
                }
                return Ok(Some(MergeProblem {
                    task_id: unit.id,
                    parent_id: unit.parent_id.unwrap_or_default(),
                    branch,
                    conflicts,
                    ..p.clone()
                }));
            }
        }
        Ok(None)
    }
}
