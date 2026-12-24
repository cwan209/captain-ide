//! A task whose merged PR was reverted, then reopened and finished again (exploratory round 3,
//! 12/23). To git the default branch has the work already and somebody took it out on purpose, so
//! merging it into the task's branch took it out there too: the new PR held the last fix only, and
//! what it fixed was gone, after the check had passed with all of it.

use std::path::Path;

use captain_core::Task;
use captain_protocol::{CaptainError, ErrorCode};

use super::ShipTrees;
use super::again::Pr;
use crate::domains::git::cmd::{git, git_ok};
use crate::domains::git::worktrees::Restacked;

/// Whether the last word of `log` (oldest first: full commit messages) about the PR is that it is
/// out: `git revert` names the commit, GitHub's button the PR; a revert can be reverted again.
fn is_out(log: &[(String, String)], merge: &str, number: u64) -> bool {
    let mut by: Option<&str> = None;
    for (sha, message) in log {
        let names = |what: &str| {
            message
                .split("This reverts commit ")
                .skip(1)
                .any(|rest| rest.len() >= 7 && what.starts_with(hex(rest)) && !hex(rest).is_empty())
        };
        match by {
            None if names(merge) || reverts_pr(message, number) => by = Some(sha),
            Some(revert) if names(revert) => by = None,
            _ => {}
        }
    }
    by.is_some()
}

fn hex(s: &str) -> &str {
    let end = s.find(|c: char| !c.is_ascii_hexdigit()).unwrap_or(s.len());
    &s[..end]
}

/// `Revert "Title (#12)" (#13)`, or a line `Reverts acme/app#12`.
fn reverts_pr(message: &str, number: u64) -> bool {
    let n = format!("#{number}");
    let subject = message.lines().next().unwrap_or_default();
    let quoted = subject
        .strip_prefix("Revert \"")
        .and_then(|s| s.rsplit_once('"'))
        .is_some_and(|(title, _)| title.ends_with(&format!("({n})")));
    quoted
        || message.lines().any(|l| {
            l.trim()
                .strip_prefix("Reverts ")
                .and_then(|r| r.trim_end_matches('.').strip_suffix(&n))
                .is_some_and(|repo| !repo.contains(' '))
        })
}

impl ShipTrees {
    /// Where the work of the merged `pr` began, when `base` on origin took that work out again.
    pub(super) async fn taken_out(
        &self,
        repo: &Path,
        base: &str,
        pr: &Pr,
    ) -> Result<Option<String>, CaptainError> {
        let Some(merge) = pr.merge_commit.as_ref().map(|c| &c.oid) else {
            return Ok(None);
        };
        let opts = self.worktrees.git_options(repo);
        let theirs = self.worktrees.remote_ref(repo, base).await;
        let range = format!("{merge}..{theirs}");
        let args = ["log", "--reverse", "--format=%H%x00%B%x01", &range, "--"];
        let log = Box::pin(git_ok(repo, &args, &opts)).await?;
        let log: Vec<(String, String)> = log
            .split('\u{1}')
            .filter_map(|c| c.trim_start().split_once('\0'))
            .map(|(sha, text)| (sha.to_owned(), text.to_owned()))
            .collect();
        if !is_out(&log, merge, pr.number) {
            return Ok(None);
        }
        let before = format!("{merge}^1");
        let args = ["merge-base", &before, &pr.head_ref_oid];
        let start = Box::pin(git(repo, &args, &opts)).await;
        if start.code != 0 {
            let why = "git cannot tell where that work began";
            return Err(not_put_back(pr, base, why));
        }
        Ok(Some(start.stdout.trim().to_owned()))
    }

    /// The commits (as `git log` takes them) of the merged `pr` that `base` took out and `branch`
    /// has again: a new PR shows them once more. By Captain or by the task's agent, or neither: an
    /// agent may merge the revert and leave it at that.
    pub(super) async fn back_again(
        &self,
        repo: &Path,
        branch: &str,
        base: &str,
        pr: &Pr,
    ) -> Option<[String; 2]> {
        let merge = &pr.merge_commit.as_ref()?.oid;
        if matches!(self.taken_out(repo, base, pr).await, Ok(None)) {
            return None;
        }
        // Doing the merged change once more changes nothing where it is. Where it was worked on
        // since, that conflicts.
        let before = format!("{merge}^1");
        let full = format!("refs/heads/{branch}");
        let once_more = self
            .worktrees
            .merged_commit(repo, &full, merge, Some(&before), "try")
            .await
            .ok()?;
        if let Ok(same) = once_more {
            let diff = ["diff", "--quiet", &full, &same, "--"];
            let opts = self.worktrees.git_options(repo);
            if Box::pin(git(repo, &diff, &opts)).await.code != 0 {
                return None;
            }
        }
        Some([pr.head_ref_oid.clone(), format!("^{before}")])
    }

    /// Brings `base` into the branch of a task whose PR was merged, with all of the task's work
    /// kept when it was reverted there; `true` when it was.
    pub(super) async fn follow_merged(
        &self,
        repo: &Path,
        task: &Task,
        base: &str,
        pr: &Pr,
    ) -> Result<(Restacked, bool), CaptainError> {
        let onto = match self.worktrees.fetch_default(repo).await {
            Ok((_, onto)) => onto,
            Err(e) => return Ok((Restacked::Busy(e.body.message), false)),
        };
        // The agent merged it already, revert and all: what is in the branch now is its choice, and
        // nothing says that the work is back.
        let full = format!("refs/heads/{}", self.worktrees.branch_of(&task.id));
        if self.worktrees.is_ancestor(repo, &onto, &full).await {
            return Ok((Restacked::Done, false));
        }
        let start = self.taken_out(repo, base, pr).await?;
        let Some(start) = start else {
            let done = self.worktrees.follow(repo, task, &pr.head_ref_oid).await;
            return Ok((
                done.unwrap_or_else(|e| Restacked::Busy(e.body.message)),
                false,
            ));
        };
        match self.worktrees.follow_reverted(repo, task, &start).await? {
            Restacked::Done => Ok((Restacked::Done, true)),
            // A PR opened now would show only what is new since, and nothing would say so.
            Restacked::Conflicts(files) => Err(not_put_back(pr, base, &files.join(", "))),
            Restacked::Busy(why) => Err(not_put_back(pr, base, &why)),
        }
    }
}

fn not_put_back(pr: &Pr, base: &str, why: &str) -> CaptainError {
    CaptainError::new(
        ErrorCode::Conflict,
        format!(
            "{} was merged and then reverted on {base}, and the task's work does not go back on top of it by itself: {why}. No new PR was opened. Reopen the task and tell its agent to revert that revert on its branch",
            pr.url
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MERGE: &str = "1111111111111111111111111111111111111111";

    fn out(messages: &[&str]) -> bool {
        let log: Vec<(String, String)> = messages
            .iter()
            .enumerate()
            .map(|(i, m)| (format!("{:040x}", 0xabcd_0000_usize + i), (*m).to_owned()))
            .collect();
        is_out(&log, MERGE, 12)
    }

    #[test]
    fn what_counts_as_a_revert_of_the_pr() {
        let by_git = format!("Revert \"x\"\n\nThis reverts commit {MERGE}.");
        assert!(out(&["other", &by_git, "more"]));
        let merge = format!(
            "Revert \"x\"\n\nThis reverts commit {MERGE}, reversing\nchanges made to 2222."
        );
        assert!(out(&[&merge]));
        assert!(out(&["Revert \"Add x (#12)\" (#13)"]));
        assert!(out(&["Revert \"Add x\" (#13)\n\nReverts acme/app#12"]));
        assert!(!out(&["Revert \"Add x (#123)\" (#13)"]));
        assert!(!out(&["Revert \"Add x\" (#13)\n\nReverts acme/app#112"]));
        assert!(!out(&[
            "Add y (#12)",
            "Mentions This reverts commit nothing"
        ]));
        assert!(!out(&[]));
    }

    #[test]
    fn a_reverted_revert_is_in_again() {
        let again = format!(
            "Reapply \"x\"\n\nThis reverts commit {:040x}.",
            0xabcd_0000_usize
        );
        assert!(!out(&["Revert \"Add x (#12)\" (#13)", &again]));
        assert!(out(&[
            "Revert \"Add x (#12)\" (#13)",
            &again,
            "Revert \"Add x (#12)\" (#15)"
        ]));
    }
}
