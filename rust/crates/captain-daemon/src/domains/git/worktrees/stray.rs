//! Work committed off the task's branch: on a detached HEAD, or on a branch the worker made. Only
//! `captain/<task>` is merged, shipped and kept, so such a task ended done with nothing landed, and
//! archiving it dropped the only reference to its commits (exploratory G3, 12/22).

use std::path::Path;

use captain_core::WorktreeRecord;
use captain_core::domains::tasks::LogParams;
use captain_protocol::CaptainError;

use super::made_here::Whose;
use super::{HEADS, SubtreeWorktrees, Worktrees, internal, lock_for};

/// Where a worktree's commits are, seen from the branch they belong on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnBranch {
    /// On it, or there is no worktree to look at.
    Yes,
    /// They were not; the branch has them now and is checked out.
    Moved(String),
    /// The worktree shows something else, but holds no work of the task's that the branch lacks.
    Elsewhere(String),
    /// Work the branch lacks, which cannot simply be added to it.
    Stray(String),
}

impl Worktrees {
    /// Puts commits made off a task's branch on it, when that takes no merge.
    pub async fn settle_branch(&self, task_id: &str) -> Result<OnBranch, CaptainError> {
        let Some(rec) = self.live_record(task_id).await? else {
            return Ok(OnBranch::Yes);
        };
        // Not while a subtask is being merged into this worktree.
        let lock = lock_for(&self.merging, task_id);
        let _held = lock.lock().await;
        self.settle_record(&rec).await
    }

    /// [`Worktrees::settle_branch`] for a caller that holds the merge lock.
    pub(super) async fn settle_record(
        &self,
        rec: &WorktreeRecord,
    ) -> Result<OnBranch, CaptainError> {
        let (dir, repo) = (Path::new(&rec.path), Path::new(&rec.repo));
        self.tie_to_base(rec).await?;
        let out = self.settle(dir, repo, &rec.branch, &rec.base_sha).await?;
        if let OnBranch::Moved(from) = &out {
            let text = format!(
                "The commits were on {from}, not on the task's branch. {} was moved to them.",
                rec.branch
            );
            self.log_note(&rec.task_id, text)?;
        }
        Ok(out)
    }

    /// The same for any worktree and its branch (a trial's variant has no record).
    pub async fn settle(
        &self,
        dir: &Path,
        repo: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<OnBranch, CaptainError> {
        let own = format!("refs/heads/{branch}");
        let at = self.raw(dir, &["symbolic-ref", "--quiet", "HEAD"]).await;
        let at = match at.code {
            0 => Some(at.stdout.trim().to_owned()),
            1 => None,
            _ => return Err(internal(format!("read HEAD: {}", at.stderr.trim()))),
        };
        if at.as_deref() == Some(own.as_str()) {
            return Ok(OnBranch::Yes);
        }
        let place = at.as_deref().map_or_else(
            || "a detached HEAD".to_owned(),
            |r| format!("branch {}", r.strip_prefix("refs/heads/").unwrap_or(r)),
        );
        let head = self.g(dir, &["rev-parse", "HEAD"]).await?;
        // Gone when the worker renamed it: the work then starts at the task's base.
        let old = self
            .raw(repo, &["rev-parse", "--verify", "--quiet", &own])
            .await;
        let old = (old.code == 0).then(|| old.stdout.trim().to_owned());
        let tip = old.as_deref().unwrap_or(base_sha);

        let busy = self.unfinished_operation(dir).await?;
        let others = at
            .as_deref()
            .is_some_and(|r| HEADS.iter().any(|ours| r.starts_with(ours)));
        let elsewhere = self
            .g(repo, &["for-each-ref", "--format=%(worktreepath)", &own])
            .await?;
        let not_tip = format!("^{tip}");
        let default = self.default_branch(repo).await;
        let not_landed = self.not_on(repo, &default).await;
        let mut args = vec!["rev-list", &head, &not_tip];
        args.extend(not_landed.iter().map(String::as_str));
        let extra = self.g(repo, &args).await?;
        let extra: Vec<&str> = extra.lines().collect();
        let whose = self.whose(dir, &head, &extra).await?;
        let ahead = ["merge-base", "--is-ancestor", tip, &head];
        if busy.is_none()
            && !others
            && elsewhere.is_empty()
            && whose == Whose::Own
            && self.raw(repo, &ahead).await.code == 0
        {
            let was = old.unwrap_or_else(|| "0".repeat(head.len()));
            // Files, index and commits stay as they are; a branch the worker made stays too.
            self.g(repo, &["update-ref", &own, &head, &was]).await?;
            self.g(dir, &["symbolic-ref", "HEAD", &own]).await?;
            tracing::info!(
                branch,
                head,
                from = place,
                "commits moved to the task's branch"
            );
            return Ok(OnBranch::Moved(place));
        }

        let why = match busy {
            Some(op) => format!(
                "{} is on {place}: a {op} there is not finished",
                dir.display()
            ),
            None => format!("{} is on {place}, not on {branch}", dir.display()),
        };
        Ok(match whose {
            Whose::Own if extra.is_empty() => OnBranch::Elsewhere(why),
            Whose::Own => OnBranch::Stray(format!(
                "{why}, and has {} commit(s) {branch} lacks",
                extra.len()
            )),
            Whose::Visited { of } => OnBranch::Elsewhere(format!(
                "{why}, and the {of} commit(s) {branch} lacks are not this task's"
            )),
            Whose::Mixed { others, of } => OnBranch::Stray(format!(
                "{why}, and {others} of the {of} commit(s) {branch} lacks are not known to be this task's"
            )),
        })
    }

    /// Before a worktree goes: its commits stay reachable, on the task's branch when they fit
    /// there and on a branch of their own otherwise.
    pub(super) async fn keep_commits(&self, rec: &WorktreeRecord) -> Result<(), CaptainError> {
        let (dir, repo) = (Path::new(&rec.path), Path::new(&rec.repo));
        if !self.is_worktree(dir).await {
            return Ok(());
        }
        if let OnBranch::Yes | OnBranch::Moved(_) = self.settle_record(rec).await? {
            return Ok(());
        }
        let head = self.g(dir, &["rev-parse", "HEAD"]).await?;
        let holder = self
            .g(
                repo,
                &[
                    "for-each-ref",
                    "--count=1",
                    "--format=%(refname)",
                    "--contains",
                    &head,
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
            )
            .await?;
        if !holder.is_empty() {
            return Ok(());
        }
        let branch = self.keep_on_branch(&rec.task_id, repo, &head).await?;
        self.log_note(
            &rec.task_id,
            format!(
                "The worktree was removed with commits that are not on {}. They are on branch {branch}.",
                self.branch_of(&rec.task_id)
            ),
        )
    }

    /// Before a delete that keeps the branches.
    pub async fn keep_subtree_commits(&self, state: &SubtreeWorktrees) -> Result<(), CaptainError> {
        for w in &state.live {
            self.keep_commits(w).await?;
        }
        Ok(())
    }

    /// A trial variant's commits, on its branch: that is what is compared and picked. What does
    /// not fit there gets a branch of its own. Returns why the worktree does not show the
    /// variant's branch, when it doesn't: what is in it then is not what a pick would give.
    pub async fn settle_variant(
        &self,
        task_id: &str,
        dir: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<Option<String>, CaptainError> {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        let Some(repo) = self.trial_variant_repo(&name, dir) else {
            return Ok(None);
        };
        let repo = Path::new(&repo);
        Ok(match self.settle(dir, repo, branch, base_sha).await? {
            OnBranch::Yes | OnBranch::Moved(_) => None,
            OnBranch::Elsewhere(why) => Some(why),
            OnBranch::Stray(why) => {
                let head = self.g(dir, &["rev-parse", "HEAD"]).await?;
                let kept = self.keep_on_branch(task_id, repo, &head).await?;
                let why = format!("{why}. They are also on branch {kept}.");
                self.log_note(task_id, why.clone())?;
                Some(why)
            }
        })
    }

    /// A rebase or bisect under way: HEAD is only passing through.
    async fn unfinished_operation(&self, dir: &Path) -> Result<Option<&'static str>, CaptainError> {
        for (file, name) in [
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("BISECT_LOG", "bisect"),
        ] {
            let args = ["rev-parse", "--path-format=absolute", "--git-path", file];
            if Path::new(&self.g(dir, &args).await?).exists() {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    pub(super) fn log_note(&self, task_id: &str, text: String) -> Result<(), CaptainError> {
        let log = LogParams {
            id: task_id.to_owned(),
            kind: "note".to_owned(),
            text,
        };
        self.store()
            .command_as("system", |c, ctx| c.task_log(ctx, &log))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "stray_tests.rs"]
mod tests;
