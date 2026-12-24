//! A branch that points at submodule commits nobody else can fetch does not go out: main would be
//! broken for every other clone, and for this one once the task is archived (exploratory G4,
//! 12/22). The person gets a card saying what to push, and the work goes out once it is pushed.

use std::sync::Arc;

use captain_core::{Ask, AskKind, Task, TaskIntent};
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use super::retry::RETRY;
use crate::domains::git::land::git_in;
use crate::domains::git::worktrees::UnpushedLink;

/// Marks the card for the desktop app; also one from before cards had a reason.
const UNPUSHED: &str = "commits in a submodule that are not pushed";

fn card(branch: &str, links: &[UnpushedLink]) -> String {
    let push: Vec<String> = links
        .iter()
        .map(|l| {
            let sha = l.sha.get(..12).unwrap_or(&l.sha);
            format!("{} push origin {sha}:refs/heads/{branch}", git_in(&l.from))
        })
        .collect();
    let paths: Vec<&str> = links.iter().map(|l| l.path.as_str()).collect();
    format!(
        "Not merged or pushed yet: {branch} points at {UNPUSHED} ({}). Nobody else could check it out. Nothing is lost. Push them, to this branch or one of your own, and Quoll goes on by itself: {}",
        paths.join(", "),
        push.join(" && ")
    )
}

pub(super) fn is_card(a: &Ask) -> bool {
    a.is_for(AskReason::SubmoduleNotPushed)
        || (a.reason.is_none() && a.kind == AskKind::Event && a.body.contains(UNPUSHED))
}

impl ShipTrees {
    /// Whether the task waits for the person to push a submodule.
    pub(super) async fn waits_for_submodule(&self, task: &Task) -> Result<bool, CaptainError> {
        let links = self.worktrees.unpushed_links(&task.id).await?;
        if links.is_empty() {
            return Ok(false);
        }
        self.card(
            task,
            &card(&self.worktrees.branch_of(&task.id), &links),
            &[RETRY],
            AskReason::SubmoduleNotPushed,
        )?;
        Ok(true)
    }

    /// Why such a card has nothing left to ask, if so; the task goes out when it was pushed.
    pub(super) async fn submodule_settled(
        self: &Arc<Self>,
        ask: &Ask,
    ) -> Result<Option<&'static str>, CaptainError> {
        let Some(id) = ask.task_id.clone() else {
            return Ok(None);
        };
        if self.store.query(|c| c.task_get(&id))?.task.task.intent != TaskIntent::Done {
            return Ok(Some("its task is open again"));
        }
        if !self.worktrees.unpushed_links(&id).await?.is_empty() {
            return Ok(None);
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = me.ship(&id).await {
                tracing::error!(task = id, error = %e, "shipping after a submodule was pushed failed");
            }
            me.look_how_it_lands(&id).await;
        });
        Ok(Some("the submodule's commits were pushed"))
    }
}
