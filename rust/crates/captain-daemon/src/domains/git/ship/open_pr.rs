//! `task.openPr` (Luke 12/22: "Worker should be able to raise PR"): a worker opens the PR of its own
//! top-level task before the task is verified, when its brief asks for one.
//!
//! The daemon does it rather than the worker's `gh`: inside the sandbox `gh` cannot reach macOS's
//! certificate service (trustd), so every call fails with a TLS error, and outside it each call is
//! a card. Here the limits are code, not a prompt: this branch only, against the default branch,
//! never forced, a draft unless config.json says otherwise, one open PR per branch.

use std::path::Path;
use std::sync::PoisonError;

use captain_core::{Task, TaskIntent};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::pr_refresh::{By, signed};
use super::{NewPr, ShipTrees, is_offline};
use crate::domains::git::land::has_no_origin;
use crate::domains::git::worktrees::Remote;
use crate::domains::subscriptions::pr_links::{PrLinks, prs_in};
use crate::domains::workspace_config::{self, PullRequestMode};
use crate::run_control::short_id;

#[derive(Debug, Deserialize)]
pub struct Params {
    pub id: String,
    pub title: Option<String>,
    pub body: Option<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Opened {
    pub url: String,
    pub created: bool,
    pub branch: String,
    pub base: String,
}

fn refuse(message: impl Into<String>, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, message).with_hint(hint)
}

/// What a worker can do about a push that failed: nothing, when only the network was away.
pub(super) fn push_hint(why: &str) -> &'static str {
    if is_offline(why) {
        "the network was away, which is not yours to fix and no reason to stop or ask: commit and hand the task over; Quoll pushes the branch and opens the PR itself once the task passes"
    } else {
        "if origin has commits you lack, `git fetch origin` and merge them; never force"
    }
}

impl ShipTrees {
    /// The permission rule already holds a worker to its own task, and a trial variant may not
    /// change its task at all (`dispatch.rs`).
    pub async fn open_for_worker(&self, p: &Params) -> Result<Opened, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.id))?.task.task;
        if task.parent_id.is_some() && !self.worktrees.is_pr_unit(&task)? {
            return Err(refuse(
                format!(
                    "{} is a subtask: it has no PR of its own",
                    short_id(&task.id)
                ),
                "commit and hand it over; its work is merged into its parent task, and the top-level task gets the PR",
            ));
        }
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Err(refuse(
                format!("{} is finished", short_id(&task.id)),
                "Quoll opens a finished task's PR itself; reopen the task to change it",
            ));
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return Err(refuse(
                format!("{} has no branch", short_id(&task.id)),
                "only a task that ran in a repository has one",
            ));
        };
        let fresh = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task.id.clone());
        if !fresh {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                "this task's PR is being opened right now",
            ));
        }
        let out = self.open_now(&task, Path::new(&rec.repo), p).await;
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&task.id);
        out
    }

    async fn open_now(
        &self,
        task: &Task,
        repo_p: &Path,
        p: &Params,
    ) -> Result<Opened, CaptainError> {
        let branch = self.worktrees.branch_of(&task.id);
        if let Remote::Unclear(names) = self.worktrees.remote(repo_p).await? {
            return Err(refuse(
                format!(
                    "this repository has several remotes ({}) and none is called origin, so nothing says where the PR goes",
                    names.join(", ")
                ),
                "commit and hand the task over: Quoll asks the person once it passes",
            ));
        }
        if has_no_origin(&self.worktrees, repo_p).await? {
            return Err(refuse(
                "this repository has no origin, so there is nowhere to open a PR",
                "commit and hand the task over: Quoll lands it on the default branch once it passes",
            ));
        }
        let on = self.base_of(task, repo_p).await?;
        let (stack, base) = (on.note(), on.branch.as_str());
        if !self.has_commits(repo_p, &branch, base).await? {
            return Err(refuse(
                format!("{branch} has no commits beyond {base}"),
                "commit your work first",
            ));
        }
        self.push_branch(repo_p, &branch).await.map_err(|why| {
            let hint = push_hint(&why);
            CaptainError::new(ErrorCode::Conflict, why).with_hint(hint)
        })?;
        // Open ones only: a merged or closed PR does not carry the new commits anywhere.
        let known = self.pr_of(repo_p, &branch, "open").await?;
        let created = known.is_none();
        // `off` stops the PR nobody asked for; this one was asked for, so it is a draft then too.
        let draft = workspace_config::load(&self.rt.config.home)
            .git
            .pull_request
            .unwrap_or_default()
            != PullRequestMode::Ready;
        let url = if let Some(url) = known {
            if p.title.is_some() || p.body.is_some() {
                let hook = self.skipped_hook(repo_p).await;
                let body = p.body.as_ref();
                let body = body.map(|b| format!("{stack}{b}{}", hook.in_pr()));
                self.worker_rewords(task, repo_p, &url, p.title.as_deref(), body.as_deref())
                    .await;
            }
            url
        } else {
            let text = self.pr_text(task, repo_p, &branch, &on).await?;
            let hook = self.skipped_hook(repo_p).await;
            let body = p.body.as_ref().unwrap_or(&text.body);
            let body = format!("{stack}{body}{}", hook.in_pr());
            let title = p.title.as_deref().unwrap_or(&text.title);
            let by = if p.body.is_some() || p.title.is_some() {
                By::Worker
            } else {
                By::Captain
            };
            let new = NewPr {
                branch: &branch,
                base,
                title,
                body: &signed(by, title, &body),
                draft,
            };
            self.create_pr(repo_p, &new).await.map_err(|why| {
                CaptainError::new(
                    ErrorCode::Internal,
                    format!("Pushed {branch}, but gh could not open a PR: {why}"),
                )
                .with_hint("this ran outside your sandbox with the person's gh login: do not retry it with gh, ask the person if the reason is not yours to fix")
            })?
        };
        let why = match (created, draft) {
            (true, true) => "opened by its worker, draft",
            (true, false) => "opened by its worker",
            (false, _) => "already open for its branch",
        };
        // Attached like any PR of the task: shown on it, and its CI and reviews wake the worker.
        if let Some((key, url)) = prs_in(&url).into_iter().next() {
            PrLinks::new(std::sync::Arc::clone(&self.store), None)
                .attach(&task.id, &key, &url, why)?;
        }
        tracing::info!(task = task.id, url, created, "PR opened for a worker");
        Ok(Opened {
            url,
            created,
            branch,
            base: base.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_hands_over_when_only_the_network_is_away() {
        let offline = push_hint("Could not push x to origin: Could not resolve host: github.com");
        assert!(offline.contains("hand the task over"), "{offline}");
        let behind = push_hint("Could not push x to origin: ! [rejected] x -> x (fetch first)");
        assert!(behind.contains("git fetch origin"), "{behind}");
    }
}
