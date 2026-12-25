//! The person's own buttons on a task's PR in the app: merge it, or call it ready for review (Luke
//! 12/24). With the person's `gh` login, and for the person alone (`permissions`): no agent merges.

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::ShipTrees;
use super::offline::is_offline;
use crate::domains::git::cmd::{GhOptions, run_gh};
use crate::domains::proc::Output;
use crate::domains::sources::pace::PrMoved;
use crate::domains::sources::pr_status::PrStatus;
use crate::domains::subscriptions::task_prs::task_prs;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Merge {
    pub id: String,
    pub url: String,
    pub head_sha: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Ready {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum How {
    Merge,
    Squash,
    Rebase,
}

impl How {
    /// From `gh repo view`'s `viewerDefaultMergeMethod`: what GitHub's own button offers first, so
    /// one the repository allows.
    pub(crate) fn of(answer: &str) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Repo {
            viewer_default_merge_method: String,
        }
        let repo: Repo = serde_json::from_str(answer).ok()?;
        match repo.viewer_default_merge_method.as_str() {
            "MERGE" => Some(Self::Merge),
            "SQUASH" => Some(Self::Squash),
            "REBASE" => Some(Self::Rebase),
            _ => None,
        }
    }

    pub(crate) const fn flag(self) -> &'static str {
        match self {
            Self::Merge => "--merge",
            Self::Squash => "--squash",
            Self::Rebase => "--rebase",
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Merged {
    pub merged: bool,
    pub how: How,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Readied {
    pub url: String,
}

/// `o/r` of `https://github.com/o/r/pull/7`, with the host in front where it is another one.
pub(crate) fn repo_of(url: &str) -> Option<&str> {
    let (repo, _) = url.strip_prefix("https://")?.split_once("/pull/")?;
    Some(repo.strip_prefix("github.com/").unwrap_or(repo))
}

pub(crate) fn failed(out: &Output) -> CaptainError {
    let why = out.stderr.trim();
    if out.timed_out || is_offline(why) {
        return CaptainError::new(
            ErrorCode::Internal,
            format!("GitHub could not be reached: {why}"),
        );
    }
    CaptainError::new(ErrorCode::Conflict, format!("GitHub refused: {why}"))
}

impl ShipTrees {
    /// The id of the task whose PR `url` is, in the tree of `id`: these take no other.
    fn holder(&self, id: &str, url: &str) -> Result<String, CaptainError> {
        let prs = self.store.query(|c| task_prs(c, id, &|_| None))?;
        let pr = prs.items.into_iter().find(|p| p.url == url);
        pr.map(|p| p.task_id).ok_or_else(|| {
            CaptainError::new(
                ErrorCode::NotFound,
                format!("{url} is not a PR of this task"),
            )
            .with_hint("`capi task prs <id>` lists them")
        })
    }

    /// `gh` where the task's repository is, for the login that goes with it.
    async fn gh_on(&self, task: &str, args: &[&str]) -> Result<Output, CaptainError> {
        let rec = self.store.query(|c| c.worktree_for_task(task))?;
        let repo = rec.map(|r| r.repo).filter(|r| Path::new(r).is_dir());
        let gh = match &repo {
            Some(repo) => self.gh(Path::new(repo)).await,
            None => GhOptions::default(),
        };
        Ok(Box::pin(run_gh(args, &gh)).await)
    }

    /// The open PR of the tree that `url` is stacked on: its branch is where a merge would go.
    async fn stacked_on(
        &self,
        id: &str,
        task: &str,
        url: &str,
    ) -> Result<Option<String>, CaptainError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Seen {
            base_ref_name: String,
        }
        let args = ["pr", "view", url, "--json", "baseRefName"];
        let seen = self.gh_on(task, &args).await?;
        // Unread, the merge itself says what is wrong.
        let Ok(Seen {
            base_ref_name: base,
        }) = serde_json::from_str(&seen.stdout)
        else {
            return Ok(None);
        };
        let prs = self.store.query(|c| task_prs(c, id, &|_| None))?;
        let open = |s: &PrStatus| s.state == "OPEN";
        let below = prs.items.into_iter().find(|p| {
            p.url != url
                && p.status.as_ref().is_none_or(open)
                && self.worktrees.branch_of(&p.task_id) == base
        });
        Ok(below.map(|p| p.url))
    }

    pub(super) async fn merge_for_person(&self, p: &Merge) -> Result<Merged, CaptainError> {
        let task = self.holder(&p.id, &p.url)?;
        let repo = repo_of(&p.url).ok_or_else(|| {
            CaptainError::new(
                ErrorCode::Validation,
                format!("{} is not a GitHub PR", p.url),
            )
        })?;
        // It would go into that PR's branch and nowhere else, and still read as merged.
        if let Some(first) = self.stacked_on(&p.id, &task, &p.url).await? {
            let why = format!("{} builds on {first}: merge that one first", p.url);
            return Err(CaptainError::new(ErrorCode::Conflict, why)
                .with_data(serde_json::json!({ "mergeFirst": first })));
        }
        let args = ["repo", "view", repo, "--json", "viewerDefaultMergeMethod"];
        let asked = self.gh_on(&task, &args).await?;
        if asked.code != 0 {
            return Err(failed(&asked));
        }
        let how = How::of(&asked.stdout).ok_or_else(|| {
            CaptainError::new(
                ErrorCode::Internal,
                "GitHub did not say how this repository merges PRs",
            )
        })?;
        let mut args = vec!["pr", "merge", &p.url, how.flag()];
        if let Some(sha) = &p.head_sha {
            args.extend(["--match-head-commit", sha]);
        }
        let out = self.gh_on(&task, &args).await?;
        // One that timed out may have merged it, and a merge queue answers 0 without having merged.
        let now = self
            .gh_on(&task, &["pr", "view", &p.url, "--json", "state"])
            .await?;
        let merged = now.code == 0 && now.stdout.contains("\"MERGED\"");
        if out.code != 0 && !merged {
            return Err(failed(&out));
        }
        self.rt.bus.emit(&PrMoved);
        tracing::info!(task, url = p.url, merged, "PR merged for the person");
        let said = if merged {
            format!("Merged by the person in Quoll: {}", p.url)
        } else {
            format!("The person asked GitHub to merge {}", p.url)
        };
        self.note(&task, said)?;
        Ok(Merged { merged, how })
    }

    pub(super) async fn ready_for_person(&self, p: &Ready) -> Result<Readied, CaptainError> {
        let task = self.holder(&p.id, &p.url)?;
        let out = self.gh_on(&task, &["pr", "ready", &p.url]).await?;
        if out.code != 0 {
            return Err(failed(&out));
        }
        self.rt.bus.emit(&PrMoved);
        self.note(
            &task,
            format!("Marked ready for review by the person: {}", p.url),
        )?;
        Ok(Readied { url: p.url.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_the_way_the_repository_does() {
        let how = |m: &str| How::of(&format!("{{\"viewerDefaultMergeMethod\":\"{m}\"}}"));
        assert_eq!(how("SQUASH").map(How::flag), Some("--squash"));
        assert_eq!(how("REBASE").map(How::flag), Some("--rebase"));
        assert_eq!(how("MERGE").map(How::flag), Some("--merge"));
        assert_eq!((how("NEW"), How::of("")), (None, None));
    }

    #[test]
    fn the_repository_is_in_the_url() {
        assert_eq!(repo_of("https://github.com/o/r/pull/7"), Some("o/r"));
        assert_eq!(
            repo_of("https://git.acme.dev/o/r/pull/7"),
            Some("git.acme.dev/o/r")
        );
        assert_eq!(repo_of("https://github.com/o/r"), None);
    }
}
