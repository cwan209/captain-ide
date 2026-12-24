//! Two PRs that build on each other and meet the same conflict (round 8 with real Claude, 12/24).
//! Both went to their agents in the same second, who wrote the same line in two ways; when the
//! lower one was merged, the upper one conflicted with that and went to an agent once more. The
//! lower one is solved first now, and the upper one takes what became of it.

use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::outgrown::{Trouble, sent_back};
use crate::domains::git::cmd::git_ok;
use crate::domains::git::send_back::logged;
use crate::domains::git::worktrees::Restacked;
use crate::domains::subscriptions::service::Observed;

const EVERY: Duration = Duration::from_secs(20);

/// An open PR that another one builds on.
struct Below {
    title: String,
    branch: String,
    /// It has a conflict of its own to solve, and somebody does.
    at_it: bool,
}

impl ShipTrees {
    /// The open PRs whose work `task`'s branch builds on.
    async fn below(
        &self,
        task: &Task,
        repo: &Path,
        onto: &str,
    ) -> Result<Vec<Below>, CaptainError> {
        let mine = self.worktrees.branch_of(&task.id);
        let waits_for = self.store.query(|c| c.task_get(&task.id))?.blockers;
        let mut out = Vec::new();
        for branch in self.worktrees.sharing(repo, task, onto).await? {
            let Some(id) = self.task_of(Some(&branch))? else {
                continue;
            };
            let Ok(got) = self.store.query(|c| c.task_get(&id)) else {
                continue;
            };
            let lower = got.task.task;
            if id == task.id
                || lower.archived_at.is_some()
                || lower.intent == TaskIntent::Cancelled
                || got.blockers.contains(&task.id)
                || !(waits_for.contains(&id)
                    || self.adds_nothing(repo, &branch, &mine, onto).await?)
                || self
                    .last_pr(repo, &branch)
                    .await?
                    .is_none_or(|p| p.state != "OPEN")
            {
                continue;
            }
            let looked_after = lower.intent == TaskIntent::Done
                || sent_back(&logged(&self.store, &id)?, Trouble::Conflict.word()).is_some();
            let full = format!("refs/heads/{branch}");
            let at_it = looked_after
                && !self.worktrees.is_ancestor(repo, onto, &full).await
                && self
                    .worktrees
                    .merged_commit(repo, &full, onto, None, "try")
                    .await?
                    .is_err();
            out.push(Below {
                title: lower.title,
                branch,
                at_it,
            });
        }
        Ok(out)
    }

    /// `lower` has no commit of its own that `upper` lacks, but `upper` has some.
    async fn adds_nothing(
        &self,
        repo: &Path,
        lower: &str,
        upper: &str,
        onto: &str,
    ) -> Result<bool, CaptainError> {
        let own = async |of: &str, not: &str| {
            let (of, not) = (format!("refs/heads/{of}"), format!("^refs/heads/{not}"));
            let not_onto = format!("^{onto}");
            let args = [
                "rev-list",
                "--no-merges",
                "--count",
                &of,
                &not,
                &not_onto,
                "--",
            ];
            let opts = self.worktrees.git_options(repo);
            Box::pin(git_ok(repo, &args, &opts)).await
        };
        Ok(own(lower, upper).await? == "0" && own(upper, lower).await? != "0")
    }

    /// `task` conflicts with `onto`: tries again with what became of the PRs below, and what the
    /// agent should know when that conflicts too. `None`: one of them is being solved first.
    pub(super) async fn after_below(
        &self,
        task: &Task,
        repo: &Path,
        onto: &str,
        o: &Observed,
    ) -> Result<Option<(Restacked, String)>, CaptainError> {
        let below = self.below(task, repo, onto).await?;
        if let Some(b) = below.iter().find(|b| b.at_it) {
            self.wait_for_below(task, o, b)?;
            return Ok(None);
        }
        let left = self.take_below(task, repo, &below).await?;
        let merged = self.merged_in(task, repo, onto).await?;
        let hint = if left.is_empty() {
            String::new()
        } else {
            format!(
                " (the PR below it has news: merge {} first and keep its version of what this task did not change)",
                left.join(", ")
            )
        };
        Ok(Some((merged, hint)))
    }

    /// `task` conflicts with `onto`, and so does the PR below it: kept until that one is solved.
    fn wait_for_below(&self, task: &Task, o: &Observed, below: &Below) -> Result<(), CaptainError> {
        self.conflicts.set(&task.id, o.clone());
        self.note(
            &task.id,
            format!(
                "Its PR conflicts, and so does the PR of \"{}\" that it builds on. That one is solved first; this one takes over what comes out.",
                below.title
            ),
        )
    }

    /// Takes in what became of the PRs below. The ones that do not merge by themselves are left
    /// for the agent, by name.
    async fn take_below(
        &self,
        task: &Task,
        repo: &Path,
        below: &[Below],
    ) -> Result<Vec<String>, CaptainError> {
        let full = format!("refs/heads/{}", self.worktrees.branch_of(&task.id));
        let mut left = Vec::new();
        for b in below {
            let theirs = format!("refs/heads/{}", b.branch);
            if self.worktrees.is_ancestor(repo, &theirs, &full).await {
                continue;
            }
            let opts = self.worktrees.git_options(repo);
            let old = Box::pin(git_ok(repo, &["rev-parse", &full], &opts)).await?;
            let message = format!("Merge {}", b.branch);
            let merged = self
                .worktrees
                .merged_commit(repo, &old, &theirs, None, &message)
                .await?;
            let done = match merged {
                Ok(new) => {
                    self.worktrees
                        .advance(repo, task, &full, &old, &new)
                        .await?
                }
                Err(files) => Restacked::Conflicts(files),
            };
            if done != Restacked::Done {
                left.push(b.branch.clone());
            }
        }
        Ok(left)
    }

    /// Looks again at conflicts that waited for the PR below. By time, not by event: that one can
    /// also be closed, archived or solved by hand.
    pub(super) fn watch_waiting(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = tick.tick() => {}
                }
                let Some(me) = me.upgrade() else { break };
                for id in me.conflicts.all().into_keys() {
                    if let Err(e) = me.look_again(&id).await {
                        tracing::warn!(task = id, error = %e, "could not look at a waiting conflict");
                    }
                }
            }
        });
    }

    async fn look_again(&self, id: &str) -> Result<(), CaptainError> {
        let Ok(got) = self.store.query(|c| c.task_get(id)) else {
            return Ok(());
        };
        let task = got.task.task;
        let busy = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(id);
        // An open one is looked at when it is done.
        if busy || task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(());
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(id))? else {
            return Ok(());
        };
        let repo = Path::new(&rec.repo);
        let (_, onto) = self.worktrees.fetch_default(repo).await?;
        if self
            .below(&task, repo, &onto)
            .await?
            .iter()
            .any(|b| b.at_it)
        {
            return Ok(());
        }
        self.kept_conflict(id).await
    }
}
