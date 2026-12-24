//! A task marked done without a passed check (exploratory TP4, 12/23). Only verified work goes out by
//! itself, so its commits stayed on its branch, the task looked finished, and nobody was told. The
//! person hears it on a card and decides there; nothing leaves the branch without their answer.

use std::path::Path;

use captain_core::domains::tasks::HistoryItem;
use captain_core::{Ask, AskListParams, Task, VerdictResult};
use captain_protocol::{AskReason, CaptainError};

use super::restored::still_told;
use super::unfinished::CARD_MARK;
use super::{ShipTrees, git};
use crate::domains::git::land::has_no_origin;
use crate::domains::git::worktrees::OnBranch;

/// In place of [`CARD_MARK`] on every card about such a task.
pub(crate) const UNVERIFIED_MARK: &str = " was marked done without passing verification. ";
/// How the text of the card that offers to deliver the work starts.
pub(super) const OFFER: &str = "Its commits are only on the branch ";
/// The answers it offers. The desktop card shows them in the person's language and sends these.
pub(super) const OPEN_PR: &str = "Open the PR";
pub(super) const MERGE: &str = "Merge it";

/// Whether the card offers to deliver the work, not one that says why it did not go out. By its
/// text when it is from before cards had a reason.
pub(super) fn is_offer(ask: &Ask) -> bool {
    ask.is_for(AskReason::WorkOffered) || (ask.reason.is_none() && ask.body.contains(OFFER))
}

/// Whether the person said on such a card to deliver the work.
pub(super) fn says_deliver(ask: &Ask) -> bool {
    is_offer(ask)
        && ask
            .answer
            .as_deref()
            .is_some_and(|a| [OPEN_PR, MERGE].contains(&a.trim()))
}

impl ShipTrees {
    pub(super) fn passed(&self, task_id: &str) -> Result<bool, CaptainError> {
        let verdicts = self.store.query(|c| c.verdict_list(task_id))?;
        Ok(verdicts
            .first()
            .is_some_and(|v| v.result == VerdictResult::Pass))
    }

    pub(super) fn mark(&self, task_id: &str) -> Result<&'static str, CaptainError> {
        Ok(if self.passed(task_id)? {
            CARD_MARK
        } else {
            UNVERIFIED_MARK
        })
    }

    /// Whether the person said so since the task was last done: work of a reopened task is new.
    pub(super) fn told_to_deliver(&self, task: &Task) -> Result<bool, CaptainError> {
        let asks = self.asks_of(task)?;
        // Asked again, about commits that came later, the first answer is spent.
        let last = asks
            .iter()
            .filter(|a| is_offer(a))
            .max_by_key(|a| (&a.created_at, &a.id));
        let Some(last) = last.filter(|a| says_deliver(a)) else {
            return Ok(false);
        };
        let since = self.done_since(task)?;
        Ok(last.answered_at.as_ref() >= Some(&since))
    }

    /// Says that the work of `task` is on its branch only, once each time the task is done.
    pub(super) async fn offer(&self, task: &Task, repo: &str) -> Result<(), CaptainError> {
        if task.archived_at.is_some() {
            return Ok(());
        }
        let repo = Path::new(repo);
        let host = !has_no_origin(&self.worktrees, repo).await?
            && self.worktrees.local_origin_dir(repo).await.is_none();
        // Without a PR host a subtask lands with its whole tree.
        if task.parent_id.is_some() && !host {
            return Ok(());
        }
        self.until_stopped(task).await?;
        if self.units_have_prs(task, repo).await? {
            return self.name_left_open(task, repo).await;
        }
        let since = self.done_since(task)?;
        let offered = self
            .asks_of(task)?
            .into_iter()
            .any(|a| is_offer(&a) && still_told(&a, &since));
        if offered {
            return Ok(());
        }
        // A subtask that had just ended may not be merged yet: the daemon was killed, or the tree
        // was ticked off a moment later. Nothing else does it now (exploratory C29, 12/24).
        self.worktrees.bring_in(&task.id).await?;
        // Work that is not even on the branch has a card of its own.
        if matches!(
            self.worktrees.settle_branch(&task.id).await?,
            OnBranch::Stray(_)
        ) {
            return self.on_branch(task).await.map(|_| ());
        }
        let branch = self.worktrees.branch_of(&task.id);
        let base = self.worktrees.default_branch(repo).await;
        if !self.has_commits(repo, &branch, &base).await?
            || self.is_in(repo, &branch, &base).await
            || (host && self.in_a_pr(task, repo, &branch).await?)
        {
            return self.name_left_open(task, repo).await;
        }
        self.has_default(repo).await?;
        let answer = if host { OPEN_PR } else { MERGE };
        self.offer_card(task, repo, &base, answer, "").await
    }

    /// The card names the work as its branch stands now; `more` goes behind.
    pub(super) async fn offer_card(
        &self,
        task: &Task,
        repo: &Path,
        base: &str,
        answer: &str,
        more: &str,
    ) -> Result<(), CaptainError> {
        self.worktrees.pin_checked(repo, &task.id).await?;
        let branch = self.worktrees.branch_of(&task.id);
        let left = self.left_open(task, repo).await?.unwrap_or_default();
        self.close_left_open(task)?;
        let text = format!("{OFFER}{branch}, not in {base}.{more}{left}");
        self.card(task, &text, &[answer], AskReason::WorkOffered)
    }

    /// Why a card with the offer has nothing left to ask, if so. Reopening and a merge into the
    /// local default branch are seen for every card.
    pub(super) async fn offer_settled(
        &self,
        ask: &Ask,
        task: &Task,
        repo: &Path,
    ) -> Result<Option<&'static str>, CaptainError> {
        let base = self.worktrees.default_branch(repo).await;
        if self
            .is_in(repo, &self.worktrees.branch_of(&task.id), &base)
            .await
        {
            return Ok(Some("its work is on the default branch"));
        }
        if self.went_with_old_tree(task, repo).await? {
            return Ok(Some("the task it was moved out of delivers it"));
        }
        let new_pr = self
            .prs_under(&task.id)?
            .iter()
            .any(|p| p.created_at > ask.created_at);
        Ok(new_pr.then_some("its work has a pull request"))
    }

    /// Whether the default branch has the work, here or as last fetched from origin.
    pub(super) async fn is_in(&self, repo: &Path, branch: &str, base: &str) -> bool {
        self.holds(repo, branch, base).await || self.on_origin(repo, branch, base).await
    }

    /// Whether `base` on origin has all of `branch`, as last fetched or pushed.
    pub(super) async fn on_origin(&self, repo: &Path, branch: &str, base: &str) -> bool {
        let (tip, theirs) = (
            format!("refs/heads/{branch}"),
            self.worktrees.remote_ref(repo, base).await,
        );
        let inside = ["merge-base", "--is-ancestor", &tip, &theirs];
        let opts = self.worktrees.git_options(repo);
        Box::pin(git(repo, &inside, &opts)).await.code == 0
    }

    pub(super) fn asks_of(&self, task: &Task) -> Result<Vec<Ask>, CaptainError> {
        let p = AskListParams {
            task_id: Some(task.id.clone()),
            ..AskListParams::default()
        };
        self.store.query(|c| c.ask_all(&p))
    }

    pub(super) fn done_since(&self, task: &Task) -> Result<String, CaptainError> {
        let mut since = String::new();
        self.each_past(task, |i| {
            if sets_intent(&i) {
                since = i.ts;
            }
        })?;
        Ok(since)
    }

    /// The task's history, oldest first.
    pub(super) fn each_past(
        &self,
        task: &Task,
        see: impl FnMut(HistoryItem),
    ) -> Result<(), CaptainError> {
        let past = self.store.query(|c| c.task_past(&task.id))?;
        past.into_iter().for_each(see);
        Ok(())
    }
}

pub(super) fn sets_intent(i: &HistoryItem) -> bool {
    i.kind == "task.updated" && i.text.contains("intent: ")
}

#[cfg(test)]
#[path = "unverified_tests.rs"]
mod tests;
