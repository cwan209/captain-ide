//! What a stopped daemon left between "done" and "delivered" (exploratory D1, 12/22). Such a task
//! looked finished, but its work was on its own branch only, with no PR and no card.
//!
//! A task is in `landing-in-flight.json` from before its first push until its PR, landing or card is
//! recorded, and the next daemon ships what is still in there. Every step can be done again: a push
//! that went through is a no-op, a PR that was opened is found by its branch, and a landing whose
//! commits are on the default branch already is only written down.
//!
//! Tasks that daemons before this file left behind are not shipped on their own: nobody knows
//! whether the person has dealt with them since. They are looked for in git and named on one card.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use captain_core::{
    AskKind, AskListParams, CreateAskParams, Task, TaskIntent, TaskTreeParams, VerdictResult,
};
use captain_protocol::CaptainError;

use super::kept_back::OFF_NOTE;
use super::units::PARENT_NOTE;
use super::unverified::sets_intent;
use super::{ShipTrees, auto_pr, pr_url};
use crate::domains::git::cmd::{git, git_ok};
use crate::domains::git::land::{by_hand, checkout_on, git_in, has_no_origin, published};
use crate::domains::workspace_config::PullRequestMode;

/// The note on each task the card names, so that it is named once.
const NAMED_NOTE: &str = "Not delivered when an earlier Quoll stopped:";
/// What `ShipTrees::ask` writes into every card about a verified task.
pub(super) const CARD_MARK: &str = " passed verification. ";

/// How `ShipTrees::failed` starts, for a delivery that broke off outside the push and the PR.
pub(super) const BROKE_OFF: &str = "Quoll could not deliver it: ";

/// Finished work that went nowhere, and how the person delivers it.
pub(super) struct Left {
    pub repo: PathBuf,
    pub branch: String,
    pub base: String,
    /// There is somewhere to open a PR, so one may exist.
    pub host: bool,
    pub how: String,
}

impl ShipTrees {
    pub(super) fn begun(&self, task_id: &str) {
        // Not `set`: what the last daemon wrote about a landing is still needed.
        self.saved.update(|m| {
            m.entry(task_id.to_owned()).or_default();
        });
    }

    pub(super) fn failed(&self, task: &Task, why: &str) -> Result<(), CaptainError> {
        let branch = self.worktrees.branch_of(&task.id);
        self.not_sent(
            task,
            &format!("{BROKE_OFF}{why}. Nothing is lost: the work is on the branch {branch}."),
        )
    }

    /// Saves where `base` is and the commit it is about to move to.
    pub(super) async fn landing_now(
        &self,
        task: &Task,
        repo: &Path,
        base: &str,
        tip: &str,
    ) -> Result<(), CaptainError> {
        let opts = self.worktrees.git_options(repo);
        let at = format!("refs/heads/{base}");
        let prev = Box::pin(git_ok(repo, &["rev-parse", &at], &opts)).await?;
        let moving = format!("{} {tip}", prev.trim());
        self.saved.update(|m| {
            m.entry(task.id.clone()).or_default().before = Some(moving);
        });
        Ok(())
    }

    /// Records a landing the last daemon made and did not get to write down. `false`: there is none.
    pub(super) async fn finish_landed(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<bool, CaptainError> {
        let Some(moving) = self.saved.get(&task.id).and_then(|s| s.before) else {
            return Ok(false);
        };
        let opts = self.worktrees.git_options(repo);
        let tip = format!("refs/heads/{branch}");
        let tip = Box::pin(git_ok(repo, &["rev-parse", &tip], &opts)).await?;
        let Some((prev, now)) = moving.split_once(' ').filter(|(_, t)| *t == tip.trim()) else {
            return Ok(false);
        };
        let repo = &checkout_on(&self.worktrees, repo, base).await;
        let note = published(&self.worktrees, repo, branch, base, prev, now).await;
        self.landed(task, note, now.to_owned(), base, None)?;
        Ok(true)
    }

    /// Finished tasks as this daemon found them, without those it will ship anyway.
    pub(super) fn finished_before(&self, pending: &HashSet<String>) -> Vec<Task> {
        if auto_pr(&self.rt.config) == PullRequestMode::Off {
            return Vec::new();
        }
        // Of those below the top, `undelivered` takes only what has a PR of its own.
        let tree = self
            .store
            .query(|c| c.task_tree(&TaskTreeParams::default()));
        match tree {
            Ok(t) => t
                .nodes
                .into_iter()
                .map(|n| n.task)
                .filter(|t| t.intent == TaskIntent::Done && !pending.contains(&t.id))
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "could not look for undelivered tasks");
                Vec::new()
            }
        }
    }

    pub(super) async fn finish_shipping(
        self: Arc<Self>,
        pending: HashSet<String>,
        done: Vec<Task>,
    ) {
        // Oldest first (ids sort by time): a stacked PR needs the one below it.
        let mut pending: Vec<String> = pending.into_iter().collect();
        pending.sort();
        for id in pending {
            tracing::info!(task = id, "delivering a task a daemon stop cut short");
            let shipped = self.ship(&id).await;
            if let Err(e) = self.arrived(&id).await {
                tracing::error!(task = id, error = %e, "work that came after its tree was done stays unsaid");
                continue;
            }
            match shipped {
                // Reopened, or not to be shipped any more. Shipping forgets its own.
                Ok(_) => {
                    if matches!(self.due(&id), Ok(None)) {
                        self.saved.forget(&id);
                    }
                }
                Err(e) => tracing::error!(task = id, error = %e, "shipping a finished tree failed"),
            }
            self.look_how_it_lands(&id).await;
        }
        self.finish_conflicts().await;
        let mut left = Vec::new();
        for t in done {
            match self.left_behind(&t).await {
                Ok(Some(how)) => left.push((t, how)),
                Ok(None) => {}
                Err(e) => {
                    tracing::warn!(task = t.id, error = %e, "could not tell whether a task was delivered");
                }
            }
        }
        if !left.is_empty()
            && let Err(e) = self.name_left(&left)
        {
            tracing::error!(error = %e, "could not report undelivered tasks");
        }
    }

    /// How the person delivers `task`, when an older daemon stopped before it did.
    async fn left_behind(&self, task: &Task) -> Result<Option<String>, CaptainError> {
        let Some(left) = self.undelivered(task).await? else {
            return Ok(None);
        };
        if left.host && self.pr_of(&left.repo, &left.branch, "all").await?.is_some() {
            return Ok(None);
        }
        Ok(Some(left.how))
    }

    /// Checked work that is only on its branch, and that nobody heard of. Does not ask for a PR.
    pub(super) async fn undelivered(&self, task: &Task) -> Result<Option<Left>, CaptainError> {
        let unit = self.worktrees.is_pr_unit(task)?;
        if task.parent_id.is_some() && !unit {
            return Ok(None);
        }
        let verdicts = self.store.query(|c| c.verdict_list(&task.id))?;
        if verdicts.first().map(|v| v.result) != Some(VerdictResult::Pass) {
            return Ok(None);
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return Ok(None);
        };
        if self.heard_of(task)? {
            return Ok(None);
        }
        let (repo, branch) = (Path::new(&rec.repo), self.worktrees.branch_of(&task.id));
        let base = self.worktrees.default_branch(repo).await;
        if !self.has_commits(repo, &branch, &base).await? || self.holds(repo, &branch, &base).await
        {
            return Ok(None);
        }
        let local = has_no_origin(&self.worktrees, repo).await?
            || self.worktrees.local_origin_dir(repo).await.is_some();
        if local {
            // A subtask lands with its whole tree.
            return Ok((!unit).then(|| Left {
                how: by_hand(repo, &branch),
                repo: repo.to_owned(),
                branch,
                base,
                host: false,
            }));
        }
        let how = format!(
            "{} push {} {branch}, then open a pull request from {branch}",
            git_in(repo),
            self.worktrees.remote_name(repo).await
        );
        Ok(Some(Left {
            how,
            repo: repo.to_owned(),
            branch,
            base,
            host: true,
        }))
    }

    /// Whether the task's history or a card says how shipping ended since it was last done.
    pub(super) fn heard_of(&self, task: &Task) -> Result<bool, CaptainError> {
        let (mut heard, mut had_pr, mut since) = (false, false, String::new());
        self.each_past(task, |i| {
            if sets_intent(&i) {
                heard = false;
                since = i.ts;
            } else if i.kind == "task.logged" {
                had_pr |= pr_url(&i.text).is_some();
                heard |= [
                    "No PR host: merged ",
                    "Nothing to open",
                    PARENT_NOTE,
                    NAMED_NOTE,
                    OFF_NOTE,
                ]
                .iter()
                .any(|end| captain_protocol::renamed(&i.text).contains(end));
            }
        })?;
        // Any PR: the next push to it is the person's or the agent's to see to.
        if had_pr {
            return Ok(true);
        }
        let asks = self.store.query(|c| {
            c.ask_all(&AskListParams {
                task_id: Some(task.id.clone()),
                ..AskListParams::default()
            })
        })?;
        let mut asks = asks.iter();
        Ok(heard || asks.any(|a| a.created_at >= since && a.body.contains(CARD_MARK)))
    }

    /// Whether merging `branch` would change nothing in `base`: the person squashed or copied it.
    pub(super) async fn holds(&self, repo: &Path, branch: &str, base: &str) -> bool {
        let opts = self.worktrees.git_options(repo);
        let base = self.worktrees.branch_ref(repo, base).await;
        let branch = format!("refs/heads/{branch}");
        let merge = ["merge-tree", "--write-tree", &base, &branch];
        let merged = Box::pin(git(repo, &merge, &opts)).await;
        let tree = format!("{base}^{{tree}}");
        let now = Box::pin(git(repo, &["rev-parse", &tree], &opts)).await;
        merged.code == 0 && now.code == 0 && merged.stdout.trim() == now.stdout.trim()
    }

    fn name_left(&self, left: &[(Task, String)]) -> Result<(), CaptainError> {
        let mut body = "An earlier Quoll stopped before it delivered finished work. These tasks passed verification, but their work is only on their own branches: not on the default branch, and in no pull request. To deliver one, run its command.".to_owned();
        for (t, how) in left {
            let _ = write!(body, "\n\n- \"{}\": {how}", t.title);
        }
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            kind: Some(AskKind::Event),
            route_to: Some("user".into()),
            task_id: match left {
                [(one, _)] => Some(one.id.clone()),
                _ => None,
            },
            body,
            run_id: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        for (t, how) in left {
            self.note(&t.id, format!("{NAMED_NOTE} {how}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "unfinished_tests.rs"]
mod tests;
