//! Subtasks a person left unfinished when they marked the whole tree done. Their agents are stopped
//! (`scheduler/finished.rs`), and what those had committed stays on the subtasks' own branches, where
//! nothing named it. The card that offers the tree's work names them too; without such work they get
//! a card of their own.

use std::path::Path;
use std::time::Duration;

use captain_core::domains::asks::DismissParams;
use captain_core::domains::runs::RunListParams;
use captain_core::{Ask, AskState, RunRole, Task, TaskIntent, TaskPhase, TaskTreeParams};
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use super::restored::still_told;
use super::unverified::is_offer;
use crate::domains::git::worktrees::branch_of;

/// Before the branches. The desktop card reads it.
const LEFT_OPEN: &str = " Unfinished subtasks keep their commits on their own branches: ";
/// Subtasks named on a card.
const SHOWN: usize = 5;
/// How long their agents may take to stop; one still at work can commit.
const STOP_POLLS: u32 = 75;
const POLL: Duration = Duration::from_millis(200);

/// Whether the card is only about such subtasks.
pub(super) fn is_card(ask: &Ask) -> bool {
    ask.is_for(AskReason::WorkNotDelivered) && ask.body.contains(LEFT_OPEN)
}

impl ShipTrees {
    /// Waits for the agents of unfinished subtasks to stop: what they commit until then counts.
    pub(super) async fn until_stopped(&self, task: &Task) -> Result<(), CaptainError> {
        let open = self.open_below(task)?;
        for _ in 0..STOP_POLLS {
            if !self.at_work(&open)? {
                break;
            }
            tokio::time::sleep(POLL).await;
        }
        Ok(())
    }

    /// What a card says about unfinished subtasks with commits that are not in `task`'s branch.
    pub(super) async fn left_open(
        &self,
        task: &Task,
        repo: &Path,
    ) -> Result<Option<String>, CaptainError> {
        let open = self.open_below(task)?;
        let own = branch_of(&task.id);
        let into = if self.worktrees.branch_exists(repo, &own).await {
            own
        } else {
            self.worktrees.default_branch(repo).await
        };
        let mut named = Vec::new();
        for t in &open {
            let branch = branch_of(&t.id);
            if self.worktrees.branch_exists(repo, &branch).await
                && self.has_commits(repo, &branch, &into).await?
            {
                named.push(format!("\"{}\" ({branch})", t.title));
            }
        }
        if named.is_empty() {
            return Ok(None);
        }
        let more = named.len().saturating_sub(SHOWN);
        named.truncate(SHOWN);
        if more > 0 {
            named.push(format!("{more} more"));
        }
        Ok(Some(format!("{LEFT_OPEN}{}", named.join(", "))))
    }

    /// The tree has nothing to offer itself: once each time it is done, a card for them alone.
    pub(super) async fn name_left_open(
        &self,
        task: &Task,
        repo: &Path,
    ) -> Result<(), CaptainError> {
        let Some(left) = self.left_open(task, repo).await? else {
            return Ok(());
        };
        let since = self.done_since(task)?;
        let told = self
            .asks_of(task)?
            .iter()
            .any(|a| is_card(a) && still_told(a, &since));
        if told {
            return Ok(());
        }
        self.card(task, left.trim_start(), &[], AskReason::WorkNotDelivered)
    }

    /// One of them was finished, given up or moved away since: a new card in place of `ask` says
    /// what is left now. The old one said that work is not delivered which its button delivers.
    pub(super) async fn name_again(&self, ask: &Ask) -> Result<(), CaptainError> {
        let (Some(id), Some(at)) = (&ask.task_id, ask.body.find(LEFT_OPEN)) else {
            return Ok(());
        };
        let (own, named) = ask.body.split_at(at);
        let task = self.store.query(|c| c.task_get(id))?.task.task;
        let Some(rec) = self.store.query(|c| c.worktree_for_task(id))? else {
            return Ok(());
        };
        let repo = Path::new(&rec.repo);
        let left = self.left_open(&task, repo).await?.unwrap_or_default();
        if left == named {
            return Ok(());
        }
        let p = DismissParams {
            id: ask.id.clone(),
            reason: Some("a new card says what is left now".into()),
        };
        self.store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        if !is_offer(ask) {
            return self.card(&task, left.trim_start(), &[], AskReason::WorkNotDelivered);
        }
        let Some(answer) = ask.options.first() else {
            return Ok(());
        };
        let base = self.worktrees.default_branch(repo).await;
        // What else the card said, e.g. which commits came after a first answer.
        let end = format!(", not in {base}.");
        let more = own.split_once(&end).map_or("", |(_, more)| more);
        self.offer_card(&task, repo, &base, answer, more).await
    }

    /// The card that offers the tree's work names them now.
    pub(super) fn close_left_open(&self, task: &Task) -> Result<(), CaptainError> {
        for a in self.asks_of(task)? {
            if a.state == AskState::Open && is_card(&a) {
                let p = DismissParams {
                    id: a.id,
                    reason: Some("one card names all of it".into()),
                };
                self.store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
            }
        }
        Ok(())
    }

    fn open_below(&self, task: &Task) -> Result<Vec<Task>, CaptainError> {
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(task.id.clone()),
                ..TaskTreeParams::default()
            })
        })?;
        Ok(tree
            .nodes
            .into_iter()
            .map(|n| n.task)
            .filter(|t| t.id != task.id && t.phase == TaskPhase::Approved)
            .filter(|t| !matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled))
            .collect())
    }

    fn at_work(&self, tasks: &[Task]) -> Result<bool, CaptainError> {
        for t in tasks {
            let live = self.store.query(|c| {
                c.run_list(&RunListParams {
                    task_id: Some(t.id.clone()),
                    live: Some(true),
                    limit: Some(50),
                    ..RunListParams::default()
                })
            })?;
            if live.items.iter().any(|r| r.role == RunRole::Worker) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
#[path = "left_open_tests.rs"]
mod tests;
