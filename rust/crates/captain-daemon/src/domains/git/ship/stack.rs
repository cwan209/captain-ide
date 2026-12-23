//! What happens to a stacked PR when the one below it is merged: it follows it onto the default
//! branch, without the lower PR's commits showing up in it again (`worktrees/restack.rs`).

use std::path::Path;
use std::sync::Arc;

use captain_core::{AskKind, CreateAskParams, Task, TaskIntent, TaskTreeParams};
use captain_protocol::CaptainError;

use super::ShipTrees;
use crate::domains::asks::Asks;
use crate::domains::git::cmd::run_gh;
use crate::domains::git::worktrees::{Restacked, branch_of};
use crate::domains::subscriptions::pr_links::task_of_branch;
use crate::domains::subscriptions::service::Observed;
use crate::run_control::short_id;

impl ShipTrees {
    /// A subtask's PR was merged: the finished ones stacked on it follow it onto the default branch.
    /// One still being worked on is brought up to date when it finishes (`push_unit`).
    pub(super) async fn on_merged(&self, o: &Observed) -> Result<(), CaptainError> {
        let head = o.change.data.get("headRef").and_then(|v| v.as_str());
        let Some(id) = head.and_then(task_of_branch) else {
            return Ok(());
        };
        let Ok(got) = self.store.query(|c| c.task_get(id)) else {
            return Ok(()); // Another home's task.
        };
        let lower = got.task.task;
        if !self.worktrees.is_pr_unit(&lower)? {
            return Ok(());
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&lower.id))? else {
            return Ok(());
        };
        let repo_p = Path::new(&rec.repo);
        let siblings = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: lower.parent_id.clone(),
                depth: Some(1),
                ..TaskTreeParams::default()
            })
        })?;
        for upper in siblings.nodes.into_iter().map(|n| n.task) {
            if upper.parent_id != lower.parent_id || upper.intent != TaskIntent::Done {
                continue;
            }
            let on = self.worktrees.stacked_on(repo_p, &upper).await?;
            if !on.iter().any(|t| t.id == lower.id) {
                continue;
            }
            self.settled(&upper.id).await;
            let branch = branch_of(&upper.id);
            if let Some(url) = self.pr_of(repo_p, &branch, "open").await
                && self.restacked(&upper, &lower, repo_p).await?
            {
                self.retarget(&upper, repo_p, &branch, &url).await?;
            }
        }
        Ok(())
    }

    /// Brings the default branch into `upper` after `lower` landed there; `false` when that needs
    /// someone, who was asked.
    pub(super) async fn restacked(
        &self,
        upper: &Task,
        lower: &Task,
        repo_p: &Path,
    ) -> Result<bool, CaptainError> {
        let why = match self.worktrees.restack(repo_p, upper, lower).await? {
            Restacked::Done => return Ok(true),
            Restacked::Conflicts(files) => format!("conflicts in {}", files.join(", ")),
            Restacked::Busy(why) => format!("git said: {why}"),
        };
        let default = self.worktrees.default_branch(repo_p).await;
        let id = short_id(&upper.id);
        let asks = Asks::new(Arc::clone(&self.rt), Arc::clone(&self.store));
        let p = CreateAskParams {
            reason: None,
            options: Vec::new(),
            kind: Some(AskKind::Stuck),
            route_to: Some(asks.route_for(&upper.id)?),
            task_id: Some(upper.id.clone()),
            body: format!(
                "\"{}\" was merged, and the PR of \"{}\" stacked on it does not merge into {default}: {why}. Reopen it (`capi task set {id} --intent todo --expect-version <v>`) and tell its worker to run `git fetch origin && git merge origin/{default}` and resolve it; Captain updates the PR when it passes again.",
                lower.title, upper.title
            ),
            run_id: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(false)
    }

    async fn retarget(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        url: &str,
    ) -> Result<(), CaptainError> {
        if let Err(why) = self.push_branch(repo_p, branch).await {
            return self.ask(task, &why);
        }
        let base = self.base_of(task, repo_p).await?.branch;
        // Not `gh pr edit`: older versions also ask for Projects (classic), which GitHub removed,
        // and fail after that whatever they were told to change.
        let path = url.trim_start_matches("https://github.com/");
        let path = format!("repos/{}", path.replace("/pull/", "/pulls/"));
        let field = format!("base={base}");
        let edit = ["api", "-X", "PATCH", &path, "-f", &field, "--silent"];
        let r = Box::pin(run_gh(&edit, &self.gh(repo_p))).await;
        if r.code != 0 {
            // Shipping again would find the PR open and leave its base alone.
            return self.ask_offering(
                task,
                &format!(
                    "The PR below {url} was merged, but gh could not point this one at {base}: {}",
                    r.stderr.trim()
                ),
                &[],
            );
        }
        self.note(
            &task.id,
            format!("The PR below was merged: {url} now has {base} merged in and goes against it."),
        )
    }
}
