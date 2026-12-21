//! The task's own work beside a trial's variants (#0 in the eval view). Trials mostly compare
//! models on finished tasks (Luke 12/21): every variant redoes the task from where it began, and
//! the work that shipped is the yardstick. Read from git and the verdicts each time; not stored.

use std::path::Path;

use captain_core::domains::trials::TrialFull;
use captain_core::{TrialState, VerdictStage};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::service::{DiffIn, TrialPicks};
use super::{Trials, not_found};
use crate::domains::code::service::CodeDiff;
use crate::domains::git::worktrees::is_build_junk;
use crate::domains::git::{Worktrees, branch_of, git_ok};
use crate::store::Store;

/// Where the task's own work is: its repository and the commit that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Original {
    pub repo: String,
    pub sha: String,
}

async fn git(wt: &Worktrees, repo: &str, args: &[&str]) -> Option<String> {
    let p = Path::new(repo);
    git_ok(p, args, &wt.git_options(p))
        .await
        .ok()
        .filter(|s| !s.is_empty())
}

/// The task's work past the trial's base, if it has any. A picked trial has none of its own: a
/// pick is refused while the task holds work, so its branch is the picked variant's.
pub async fn original(store: &Store, wt: &Worktrees, full: &TrialFull) -> Option<Original> {
    if full.trial.state == TrialState::Picked {
        return None;
    }
    let task = &full.trial.task_id;
    let rec = store.query(|c| c.worktree_for_task(task)).ok()??;
    let live = rec.removed_at.is_none() && wt.is_worktree(Path::new(&rec.path)).await;
    let branch = format!("refs/heads/{}^{{commit}}", branch_of(task));
    let mut sha = None;
    if live {
        sha = git(wt, &rec.path, &["rev-parse", "HEAD"]).await;
    }
    if sha.is_none() {
        sha = git(
            wt,
            &rec.repo,
            &["rev-parse", "--verify", "--quiet", &branch],
        )
        .await;
    }
    let sha = match (sha, &rec.merged_sha) {
        (Some(s), _) => s,
        // Branch deleted after landing: a merge commit's second parent is the task's tip.
        (None, Some(m)) => {
            let parents = git(wt, &rec.repo, &["rev-list", "--parents", "-n", "1", m]).await?;
            parents.split_whitespace().nth(2).unwrap_or(m).to_owned()
        }
        (None, None) => return None,
    };
    (sha != full.trial.base_sha).then_some(Original {
        repo: rec.repo,
        sha,
    })
}

impl Trials {
    /// `trial.show`'s `baseline`: the original work's size against the trial's base and the
    /// task's last verdict; null when the task has no work of its own.
    pub async fn baseline(&self, full: &TrialFull) -> Value {
        let Some(o) = original(&self.store, &self.worktrees, full).await else {
            return Value::Null;
        };
        let range = format!("{}..{}", full.trial.base_sha, o.sha);
        let numstat = git(&self.worktrees, &o.repo, &["diff", "--numstat", &range])
            .await
            .unwrap_or_default();
        let (files, ins, del) = numstat_size(&numstat);
        let verdict = self
            .store
            .query(|c| c.verdict_list(&full.trial.task_id))
            .ok()
            .and_then(|vs| vs.into_iter().find(|v| v.stage == VerdictStage::Verifier))
            .map(|v| json!({ "verdict": v.result, "passed": v.passed, "total": v.total }));
        json!({
            "branch": branch_of(&full.trial.task_id),
            "sha": o.sha,
            "diff": { "files": files, "insertions": ins, "deletions": del },
            "verdict": verdict,
        })
    }

    /// `trial.show` with the task's own work (async: it reads git).
    pub async fn show_with_baseline(&self, r: &str) -> Result<Value, CaptainError> {
        let mut shown = self.show(r)?;
        let full = self.store.query(|c| c.trial_get(r))?;
        let baseline = self.baseline(&full).await;
        if let Some(m) = shown.as_object_mut() {
            m.insert("baseline".into(), baseline);
        }
        Ok(shown)
    }
}

impl TrialPicks {
    /// `trial.diff --original`: the task's own work (old side) against variant a's committed work.
    pub(super) async fn diff_with_original(
        &self,
        full: &TrialFull,
        p: &DiffIn,
    ) -> Result<CodeDiff, CaptainError> {
        if p.b.is_some() {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "give b or original, not both",
            ));
        }
        let task = &full.trial.task_id;
        let o = original(&self.store, &self.worktrees, full)
            .await
            .ok_or_else(|| {
                not_found(format!(
                    "task {task} has no work of its own beside trial {}",
                    full.trial.id
                ))
            })?;
        let (branch, _) = Self::place_of_variant(full, p.a)?;
        let to = self
            .rev(&o.repo, &branch)
            .await
            .ok_or_else(|| not_found(format!("variant {}'s branch {branch} is gone", p.a)))?;
        let from = o.sha;
        self.code
            .range_diff(
                task,
                &o.repo,
                &from,
                Some(&to),
                p.path.as_deref(),
                p.max_bytes,
                None,
            )
            .await
    }
}

/// Files, insertions and deletions in `git diff --numstat` output (binary files count as files).
#[must_use]
pub fn numstat_size(numstat: &str) -> (i64, i64, i64) {
    numstat
        .lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            let (a, d, path) = (p.next()?, p.next()?, p.next()?);
            (!is_build_junk(path)).then_some((a, d))
        })
        .fold((0, 0, 0), |(f, i, d), (a, b)| {
            (
                f + 1,
                i + a.parse::<i64>().unwrap_or(0),
                d + b.parse::<i64>().unwrap_or(0),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::numstat_size;

    #[test]
    fn numstat_counts_binary_files_without_lines() {
        assert_eq!(
            numstat_size("3\t1\ta.js\n-\t-\tlogo.png\n10\t0\tb.md\n"),
            (3, 13, 1)
        );
        assert_eq!(numstat_size("-\t-\tpkg/__pycache__/m.pyc\n"), (0, 0, 0));
        assert_eq!(numstat_size(""), (0, 0, 0));
    }
}
