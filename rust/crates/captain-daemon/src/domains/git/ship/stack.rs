//! What happens to a stacked PR when the one below it is merged: it follows it onto the default
//! branch, without the lower PR's commits showing up in it again (`worktrees/restack.rs`).

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::asks::DismissParams;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_core::{
    AskKind, AskListParams, AskState, CreateAskParams, Task, TaskIntent, TaskTreeParams,
};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::landing::STOP_WAIT;
use super::outgrown::{AT_BASE, BACK_NOTE, MAX_FIXES, MAX_ROUNDS};
use super::pr_refresh::api_path;
use super::units::Base;
use crate::domains::asks::Asks;
use crate::domains::git::cmd::{git_ok, run_gh};
use crate::domains::git::integration::asks_for_order;
use crate::domains::git::send_back::SendBack;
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
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&lower.id))? else {
            return Ok(());
        };
        if self.worktrees.is_pr_unit(&lower)? {
            self.unit_merged(&lower, &rec).await?;
        }
        self.above_landed(&lower, Path::new(&rec.repo)).await
    }

    async fn unit_merged(&self, lower: &Task, rec: &WorktreeRecord) -> Result<(), CaptainError> {
        self.went_first(&lower.id)?;
        let repo_p = Path::new(&rec.repo);
        self.catch_up(lower, repo_p).await?;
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
            if let Some(url) = self.pr_of(repo_p, &branch, "open").await?
                && self.restacked(&upper, lower, repo_p).await?
            {
                self.retarget(&upper, repo_p, &branch, &url).await?;
            }
        }
        Ok(())
    }

    /// Which PR goes first is decided: the others conflict with the default branch now, and that is
    /// their agents' work.
    fn went_first(&self, id: &str) -> Result<(), CaptainError> {
        let open = AskListParams {
            task_id: Some(id.to_owned()),
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        for a in self.store.query(|c| c.ask_all(&open))? {
            if asks_for_order(&a) {
                let p = DismissParams {
                    id: a.id,
                    reason: Some("its PR is merged".into()),
                };
                self.store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
            }
        }
        Ok(())
    }

    /// Brings the default branch into `upper` after `lower` landed there; `false` when that needs
    /// its agent, who was told, or the person, who was asked.
    pub(super) async fn restacked(
        &self,
        upper: &Task,
        lower: &Task,
        repo_p: &Path,
    ) -> Result<bool, CaptainError> {
        let mut done = self.worktrees.restack(repo_p, upper, lower).await?;
        if matches!(done, Restacked::Conflicts(_)) {
            let (_, onto) = self.worktrees.fetch_default(repo_p).await?;
            if let Some(merged) = self.past_squashes(upper, repo_p, &onto).await? {
                done = merged;
            }
        }
        let why = match done {
            Restacked::Done => return Ok(true),
            Restacked::Conflicts(files) => {
                if self.told_agent(upper, lower, repo_p, &files).await? {
                    return Ok(false);
                }
                format!("conflicts in {}", files.join(", "))
            }
            Restacked::Busy(why) => format!("git said: {why}"),
        };
        let default = self.worktrees.default_branch(repo_p).await;
        let id = short_id(&upper.id);
        let remote = self.worktrees.remote_name(repo_p).await;
        let asks = Asks::new(Arc::clone(&self.rt), Arc::clone(&self.store));
        let p = CreateAskParams {
            reason: None,
            options: Vec::new(),
            kind: Some(AskKind::Stuck),
            route_to: Some(asks.route_for(&upper.id)?),
            task_id: Some(upper.id.clone()),
            body: format!(
                "\"{}\" was merged, and the PR of \"{}\" stacked on it does not merge into {default}: {why}. Reopen it (`capi task set {id} --intent todo --expect-version <v>`) and tell its worker to run `git fetch {remote} && git merge {remote}/{default}` and resolve it; Captain updates the PR when it passes again.",
                lower.title, upper.title
            ),
            run_id: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(false)
    }

    /// The conflict is its agent's work, as any other of its PR (`outgrown.rs`); when that is done,
    /// the PR follows. `false`: it tried often enough.
    async fn told_agent(
        &self,
        upper: &Task,
        lower: &Task,
        repo_p: &Path,
        files: &[String],
    ) -> Result<bool, CaptainError> {
        let now = self.store.query(|c| c.task_get(&upper.id))?.task.task;
        if now.intent != TaskIntent::Done {
            return Ok(true);
        }
        let (default, onto) = self.worktrees.fetch_default(repo_p).await?;
        let mark = format!("{BACK_NOTE} conflict:");
        let (failed, all) = self.tries(&now, repo_p, &branch_of(&now.id), &mark).await?;
        if failed >= MAX_FIXES || all >= MAX_ROUNDS {
            return Ok(false);
        }
        let opts = self.worktrees.git_options(repo_p);
        let at = Box::pin(git_ok(repo_p, &["rev-parse", "--short=12", &onto], &opts)).await?;
        let files = files.join(", ");
        let log = format!(
            "{mark} the PR below it was merged, and it conflicts with {default} in {files}; sent back to its agent ({} of {MAX_FIXES}){AT_BASE}{at}",
            failed + 1
        );
        let id = &now.id;
        let remote = self.worktrees.remote_name(repo_p).await;
        let note = format!(
            "[captain] Task {} \"{}\" was done. The PR of \"{}\", which its own PR is stacked on, was merged, and now this branch conflicts with {default} in {files}. The task is open again; resolving this is your job. Run `git fetch {remote} {default}` and `git merge {onto}`, fix every conflicted file so that both sides' work survives (see what landed with `git log HEAD..{onto}` and `git diff HEAD...{onto}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it, and never force a push. Then run the task's checks again, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`. Captain updates the PR when it is done.\n\nAsk (`capi ask create`) only if you cannot tell what is right.",
            short_id(id),
            now.title,
            lower.title
        );
        let back = SendBack {
            rt: &self.rt,
            store: &self.store,
            stop_wait: STOP_WAIT,
        };
        back.send(&now, log, &note).await?;
        Ok(true)
    }

    async fn retarget(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        url: &str,
    ) -> Result<(), CaptainError> {
        if !self.pushed(task, repo_p, branch).await? {
            return Ok(());
        }
        let on = self.base_of(task, repo_p).await?;
        self.point_at(task, repo_p, &on, url).await
    }

    /// The open PR of `task` goes against a branch whose own PR is merged: merged there, its work
    /// reaches nobody. It was so when its agent had to resolve a conflict first (real use, 12/23).
    /// A base that the person chose stays.
    pub(super) async fn base_is_gone(
        &self,
        repo_p: &Path,
        goes_to: &str,
        on: &Base,
    ) -> Result<bool, CaptainError> {
        Ok(goes_to != on.branch
            && task_of_branch(goes_to).is_some()
            && self.pr_of(repo_p, goes_to, "merged").await?.is_some())
    }

    pub(super) async fn point_at(
        &self,
        task: &Task,
        repo_p: &Path,
        on: &Base,
        url: &str,
    ) -> Result<(), CaptainError> {
        let base = &on.branch;
        let path = api_path(url);
        let field = format!("base={base}");
        let edit = ["api", "-X", "PATCH", &path, "-f", &field, "--silent"];
        let r = Box::pin(run_gh(&edit, &self.gh(repo_p).await)).await;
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
        // It said that it is stacked on that one.
        self.refresh_text(task, repo_p, on, url).await;
        self.note(
            &task.id,
            format!("The PR below was merged: {url} now has {base} merged in and goes against it."),
        )
    }
}
