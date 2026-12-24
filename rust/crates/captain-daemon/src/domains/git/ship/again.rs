//! A finished task whose branch had a PR before (exploratory G24, 12/22). GitHub freezes a merged or
//! closed PR at the commit it had then: what is pushed to the branch later is in no PR, so a
//! reopened task's new work stayed on its branch and nobody was told. Only an open PR, or one that
//! already holds the branch's newest commit, is this work's PR; anything newer gets another.

use std::fmt::Write as _;
use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;
use serde::Deserialize;

use super::ShipTrees;
use super::gh_read;
use crate::domains::git::cmd::{GhOptions, GitOptions, NOT_THEIRS, git, git_ok};
use crate::domains::git::worktrees::{Restacked, Worktrees};

/// One PR as `gh pr list --json` describes it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pr {
    pub number: u64,
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    pub head_ref_oid: String,
    pub base_ref_name: String,
    /// What the merge made on the base; GitHub gives none for a PR that was not merged.
    #[serde(default)]
    pub merge_commit: Option<Commit>,
    #[serde(default)]
    is_cross_repository: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct Commit {
    pub oid: String,
}

/// What a branch's earlier PRs mean for the work on it now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Past {
    /// This PR carries the work; what to say about it.
    Has {
        url: String,
        note: String,
        /// Where it goes while it is open: it can still be merged, so its base and text matter.
        goes_to: Option<String>,
    },
    /// No PR does. The one before, if any, for the note.
    Needs(Option<String>),
}

/// The PR that matters: the open one, else the newest. Not somebody's fork with the same branch
/// name, which `gh pr list --head` returns too.
fn newest(prs: Vec<Pr>) -> Option<Pr> {
    prs.into_iter()
        .filter(|p| !p.is_cross_repository)
        .max_by_key(|p| (p.state == "OPEN", p.number))
}

/// Whether the newest PR of `branch` is merged. `false` also where there are no PRs.
pub(in crate::domains::git) async fn delivered(
    worktrees: &Worktrees,
    repo: &Path,
    branch: &str,
) -> Result<bool, CaptainError> {
    let gh = GhOptions {
        cwd: Some(repo),
        git_pin: worktrees.git_options(repo).pin,
        repo: worktrees.gh_repo(repo).await,
        ..GhOptions::default()
    };
    let last = newest_pr(branch, &gh).await?;
    Ok(last.is_some_and(|p| p.state == "MERGED"))
}

async fn newest_pr(branch: &str, gh: &GhOptions<'_>) -> Result<Option<Pr>, CaptainError> {
    Ok(newest(all_prs(branch, gh).await?))
}

async fn all_prs(branch: &str, gh: &GhOptions<'_>) -> Result<Vec<Pr>, CaptainError> {
    let fields = "number,url,state,headRefOid,baseRefName,mergeCommit,isCrossRepository";
    let args = [
        "pr", "list", "--head", branch, "--state", "all", "--json", fields, "--limit", "50",
    ];
    let Some(found) = gh_read::ask(&args, gh).await? else {
        return Ok(Vec::new());
    };
    Ok(serde_json::from_str(&found).unwrap_or_else(|e| {
        tracing::warn!(branch, error = %e, "gh pr list answered something else");
        Vec::new()
    }))
}

impl ShipTrees {
    /// Whether the pushed `branch` needs a (new) PR against `base`. After a merged one the branch
    /// first gets the default branch: a squash made one new commit of the old ones, which the new
    /// PR would otherwise show again and conflict with.
    pub(super) async fn past_pr(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Past, CaptainError> {
        let Some(last) = self.last_pr(repo_p, branch).await? else {
            return Ok(Past::Needs(None));
        };
        let has = |note: String| {
            Ok(Past::Has {
                url: last.url.clone(),
                note,
                goes_to: (last.state == "OPEN").then(|| last.base_ref_name.clone()),
            })
        };
        if last.state == "OPEN" {
            return has(format!(
                "Pushed {branch}; it already has a PR: {}",
                last.url
            ));
        }
        let was = last.state.to_lowercase();
        let opts = self.worktrees.git_options(repo_p);
        let full = format!("refs/heads/{branch}");
        self.fetch_head(repo_p, &last).await;
        let inside = ["merge-base", "--is-ancestor", &full, &last.head_ref_oid];
        let missed = self.missed_main(repo_p, &last).await?;
        if !missed && Box::pin(git(repo_p, &inside, &opts)).await.code == 0 {
            return has(format!(
                "No new PR: everything on {branch} was in {}, which is {was}.",
                last.url
            ));
        }
        let mut ended = format!("{} is {was}", last.url);
        if missed {
            if let Some(url) = self.carried_by(repo_p, branch, &last).await? {
                return has(format!("No new PR: everything on {branch} is in {url}."));
            }
            let _ = write!(ended, " into {}, not into {base}", last.base_ref_name);
            let onto = self.worktrees.branch_ref(repo_p, base).await;
            let same = ["diff", "--quiet", &onto, &full, "--"];
            if Box::pin(git(repo_p, &same, &opts)).await.code == 0 {
                return has(format!(
                    "No new PR: {base} already has everything on {branch}."
                ));
            }
        }
        if last.state == "MERGED"
            && last.base_ref_name == base
            && base == self.worktrees.default_branch(repo_p).await
        {
            let old = Box::pin(git_ok(repo_p, &["rev-parse", &full], &opts)).await?;
            let (merged, reverted) = self.follow_merged(repo_p, task, base, &last).await?;
            if reverted {
                ended = format!(
                    "{} was merged and then reverted on {base}, and the new one has all of the task's work again",
                    last.url
                );
            }
            match merged {
                Restacked::Done => {
                    let onto = self.worktrees.remote_ref(repo_p, base).await;
                    let same = ["diff", "--quiet", &onto, &full, "--"];
                    if Box::pin(git(repo_p, &same, &opts)).await.code == 0 {
                        return has(format!(
                            "No new PR: {base} already has everything on {branch}. The last one was {}.",
                            last.url
                        ));
                    }
                    let new = Box::pin(git_ok(repo_p, &["rev-parse", &full], &opts)).await?;
                    if new != old
                        && let Err(why) = self.push_branch(repo_p, branch).await
                    {
                        tracing::warn!(task = task.id, why, "merged default branch not pushed");
                    }
                }
                // The new PR shows the conflict, and that wakes the task's agent (§14.4).
                why => {
                    tracing::info!(task = task.id, ?why, "new PR without the default branch");
                }
            }
        }
        Ok(Past::Needs(Some(ended)))
    }

    /// Whether a PR has everything on `branch`, open or not: then its page and its state say where
    /// the work is. When gh does not answer, one on record counts.
    pub(super) async fn in_a_pr(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
    ) -> Result<bool, CaptainError> {
        let Some(last) = self.last_pr(repo_p, branch).await? else {
            return Ok(!self.prs_under(&task.id)?.is_empty());
        };
        self.fetch_head(repo_p, &last).await;
        let full = format!("refs/heads/{branch}");
        let inside = ["merge-base", "--is-ancestor", &full, &last.head_ref_oid];
        let opts = self.worktrees.git_options(repo_p);
        Ok(Box::pin(git(repo_p, &inside, &opts)).await.code == 0)
    }

    /// The newest merged PR of `branch`, also when it has a newer one that is open: that one is
    /// about the work since.
    pub(super) async fn merged_pr(
        &self,
        repo_p: &Path,
        branch: &str,
    ) -> Result<Option<Pr>, CaptainError> {
        Ok(newest(self.merged_prs(repo_p, branch).await?))
    }

    pub(super) async fn merged_prs(
        &self,
        repo_p: &Path,
        branch: &str,
    ) -> Result<Vec<Pr>, CaptainError> {
        let mut prs = all_prs(branch, &self.gh(repo_p).await).await?;
        prs.retain(|p| p.state == "MERGED" && !p.is_cross_repository);
        Ok(prs)
    }

    pub(super) async fn last_pr(
        &self,
        repo_p: &Path,
        branch: &str,
    ) -> Result<Option<Pr>, CaptainError> {
        newest_pr(branch, &self.gh(repo_p).await).await
    }

    /// The PR may have ended with commits this repository never had ("Update branch" on GitHub).
    pub(super) async fn fetch_head(&self, repo_p: &Path, pr: &Pr) {
        let opts = GitOptions {
            network: true,
            ..self.worktrees.git_options(repo_p)
        };
        let commit = format!("{}^{{commit}}", pr.head_ref_oid);
        if Box::pin(git(repo_p, &["cat-file", "-e", &commit], &opts))
            .await
            .code
            != 0
        {
            let head = format!("refs/pull/{}/head", pr.number);
            let remote = self.worktrees.remote_name(repo_p).await;
            let _ = Box::pin(git(
                repo_p,
                &["fetch", "--quiet", NOT_THEIRS, &remote, &head],
                &opts,
            ))
            .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_open_pr_wins_then_the_newest_and_never_a_forks() {
        let prs = |json: &str| newest(serde_json::from_str(json).unwrap()).map(|p| p.number);
        let pr = |n: u64, state: &str, fork: bool| {
            format!(
                r#"{{"number":{n},"url":"u","state":"{state}","headRefOid":"a","baseRefName":"main","isCrossRepository":{fork}}}"#
            )
        };
        let (a, b, c) = (
            pr(1, "OPEN", false),
            pr(2, "MERGED", false),
            pr(3, "CLOSED", false),
        );
        assert_eq!(prs(&format!("[{b},{a},{c}]")), Some(1));
        assert_eq!(prs(&format!("[{b},{c}]")), Some(3));
        assert_eq!(prs(&format!("[{}]", pr(4, "OPEN", true))), None);
        assert_eq!(prs("[]"), None);
    }
}
