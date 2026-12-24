//! The commit a task's work stood at when it was last looked at: by the check that passed it, or by
//! the card that asked the person to deliver it. The branch may go on after that (a process its
//! agent left behind, a person in its terminal), and the new commits landed on the default branch
//! with the word "passed" on them (exploratory test, 12/23). Kept as `refs/captain/checked/<task>`:
//! no branch, so it is never pushed or merged.

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};

use super::Worktrees;
use super::naming::may_be_of;

const CHECKED: &str = "refs/captain/checked/";

fn checked_ref(task_id: &str) -> String {
    format!("{CHECKED}{task_id}")
}

impl Worktrees {
    /// The work of `task_id` was looked at as its branch stands now.
    pub async fn pin_checked(&self, repo: &Path, task_id: &str) -> Result<(), CaptainError> {
        let tip = format!("refs/heads/{}", self.branch_of(task_id));
        self.g(repo, &["update-ref", &checked_ref(task_id), &tip])
            .await?;
        Ok(())
    }

    /// The same for a verdict about `state` (see `state`, whose first line is HEAD): a commit that
    /// comes while the verdict is acted on is not in it. Without a branch of its own nothing of the
    /// task lands.
    pub async fn pin_judged(&self, task_id: &str, state: &str) {
        let Ok(Some(w)) = self.store().query(|c| c.worktree_for_task(task_id)) else {
            return;
        };
        let Some(head) = state
            .lines()
            .next()
            .map(str::trim)
            .filter(|h| !h.is_empty())
        else {
            return;
        };
        let pin = ["update-ref", &checked_ref(task_id), head];
        if let Err(err) = self.g(Path::new(&w.repo), &pin).await {
            tracing::warn!(task = task_id, error = %err, "could not note which commit was checked");
        }
    }

    /// The commit that was looked at, if the task's branch still has it.
    pub async fn checked_commit(&self, repo: &Path, task_id: &str) -> Option<String> {
        let checked = checked_ref(task_id);
        let tip = format!("refs/heads/{}", self.branch_of(task_id));
        let inside = ["merge-base", "--is-ancestor", &checked, &tip];
        if self.raw(repo, &inside).await.code != 0 {
            return None;
        }
        let sha = self.g(repo, &["rev-parse", &checked]).await.ok()?;
        Some(sha.trim().to_owned())
    }

    async fn there(&self, repo: &Path, name: &str) -> bool {
        let known = ["rev-parse", "--verify", "--quiet", name];
        self.raw(repo, &known).await.code == 0
    }

    pub async fn drop_checked(&self, repo: &Path, task_id: &str) {
        let _ = self
            .raw(repo, &["update-ref", "-d", &checked_ref(task_id)])
            .await;
    }

    /// The same once `branch` is deleted. Its task is deleted before it, and its record with that.
    pub(super) async fn drop_checked_of_gone(&self, repo: &Path, branch: &str) {
        let all = ["for-each-ref", "--format=%(refname)", CHECKED];
        for full in self.raw(repo, &all).await.stdout.lines() {
            if let Some(id) = full.strip_prefix(CHECKED)
                && may_be_of(branch, id)
                && self
                    .task(id)
                    .is_err_and(|e| e.body.code == ErrorCode::NotFound)
            {
                self.drop_checked(repo, id).await;
            }
        }
    }

    /// Commits of `tip` that came after that, oldest first, each as `` `sha` "subject" ``. Not
    /// those of `base`, nor merges, nor the looked-at ones rebased. Empty where nothing was kept.
    pub async fn came_after(
        &self,
        repo: &Path,
        task_id: &str,
        tip: &str,
        base: &str,
    ) -> Result<Vec<String>, CaptainError> {
        let checked = checked_ref(task_id);
        if !self.there(repo, &checked).await {
            return Ok(Vec::new());
        }
        let range = format!("{checked}...{tip}");
        let mut log = vec![
            "log",
            "--reverse",
            "--no-merges",
            "--cherry-pick",
            "--right-only",
            "--format=`%h` \"%s\"",
            &range,
            "--not",
        ];
        // The default branch may be known only here, or only as fetched.
        let bases = [
            format!("refs/heads/{base}"),
            format!("refs/remotes/origin/{base}"),
        ];
        for b in &bases {
            if self.there(repo, b).await {
                log.push(b);
            }
        }
        let out = self.g(repo, &log).await?;
        Ok(out.lines().map(ToOwned::to_owned).collect())
    }
}
