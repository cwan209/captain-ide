//! What happens to a stacked PR when the one below it is merged: it follows it onto the default
//! branch, or the one it was merged into, without the lower PR's commits showing up in it again (`worktrees/restack.rs`).

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::asks::DismissParams;
use captain_core::domains::worktrees::WorktreeRecord;
use captain_core::{AskKind, AskListParams, AskState, CreateAskParams, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::landing::STOP_WAIT;
use super::outgrown::{AT_BASE, BACK_NOTE, MAX_FIXES, MAX_ROUNDS};
use super::pr_refresh::api_path;
use super::units::Base;
use super::went_into::WentInto;
use crate::domains::asks::Asks;
use crate::domains::git::cmd::{git_ok, run_gh};
use crate::domains::git::integration::asks_for_order;
use crate::domains::git::send_back::SendBack;
use crate::domains::git::worktrees::{Restacked, is_task_branch};
use crate::domains::subscriptions::service::Observed;
use crate::run_control::short_id;

impl ShipTrees {
    /// A subtask's PR was merged: the finished ones stacked on it follow it.
    /// One still being worked on is brought up to date when it finishes (`push_unit`).
    pub(super) async fn on_merged(&self, o: &Observed) -> Result<(), CaptainError> {
        let head = o.change.data.get("headRef").and_then(|v| v.as_str());
        let Some(id) = self.task_of(head)? else {
            return Ok(());
        };
        let Ok(got) = self.store.query(|c| c.task_get(&id)) else {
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
        for upper in self.worktrees.other_units(lower)? {
            if upper.intent != TaskIntent::Done {
                continue;
            }
            let on = self.worktrees.stacked_on(repo_p, &upper).await?;
            let Some((below, went)) = self.stands_on(repo_p, on, lower).await? else {
                continue;
            };
            self.settled(&upper.id).await;
            let branch = self.worktrees.branch_of(&upper.id);
            if let Some(url) = self.pr_of(repo_p, &branch, "open").await?
                && self.restacked(&upper, &below, repo_p, &went).await?
            {
                self.retarget(&upper, repo_p, &branch, &url).await?;
            }
        }
        Ok(())
    }

    /// The one of `on` whose work landed with the PR of `lower`: `lower`, or one whose PR was merged
    /// into its branch before.
    async fn stands_on(
        &self,
        repo_p: &Path,
        on: Vec<Task>,
        lower: &Task,
    ) -> Result<Option<(Task, WentInto)>, CaptainError> {
        let landed = self.worktrees.branch_of(&lower.id);
        for t in on {
            let below = self.worktrees.branch_of(&t.id);
            let went = match self.went_into(repo_p, &below).await? {
                Some(went) if went.through.contains(&landed) => went,
                // The list of PRs can be behind what the poll saw.
                None if below == landed => WentInto {
                    into: self.worktrees.default_branch(repo_p).await,
                    through: vec![below],
                    heads: Vec::new(),
                },
                _ => continue,
            };
            return Ok(Some((t, went)));
        }
        Ok(None)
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

    /// Brings the branch that `lower` went into into `upper`; `false` when that needs
    /// its agent, who was told, or the person, who was asked.
    pub(super) async fn restacked(
        &self,
        upper: &Task,
        lower: &Task,
        repo_p: &Path,
        went: &WentInto,
    ) -> Result<bool, CaptainError> {
        let into = &went.into;
        let left = self.left_at(repo_p, upper, went).await;
        let mut done = self.worktrees.restack(repo_p, upper, left, into).await?;
        if matches!(done, Restacked::Conflicts(_)) {
            let onto = self.worktrees.fetch_branch(repo_p, into).await?;
            if let Some(merged) = self.past_squashes(upper, repo_p, &onto).await? {
                done = merged;
            }
        }
        let why = match done {
            Restacked::Done => return Ok(true),
            Restacked::Conflicts(files) => {
                if self
                    .told_agent(upper, lower, repo_p, (into, &files))
                    .await?
                {
                    return Ok(false);
                }
                format!("conflicts in {}", files.join(", "))
            }
            Restacked::Busy(why) => format!("git said: {why}"),
        };
        let id = short_id(&upper.id);
        let remote = self.worktrees.remote_name(repo_p).await;
        let asks = Asks::new(Arc::clone(&self.rt), Arc::clone(&self.store));
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            kind: Some(AskKind::Stuck),
            route_to: Some(asks.route_for(&upper.id)?),
            task_id: Some(upper.id.clone()),
            body: format!(
                "\"{}\" was merged, and the PR of \"{}\" stacked on it does not merge into {into}: {why}. Reopen it (`capi task set {id} --intent todo --expect-version <v>`) and tell its worker to run `git fetch {remote} && git merge {remote}/{into}` and resolve it; Quoll updates the PR when it passes again.",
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
        (into, files): (&str, &[String]),
    ) -> Result<bool, CaptainError> {
        let now = self.store.query(|c| c.task_get(&upper.id))?.task.task;
        if now.intent != TaskIntent::Done {
            return Ok(true);
        }
        let onto = self.worktrees.fetch_branch(repo_p, into).await?;
        let mark = format!("{BACK_NOTE} conflict:");
        let (failed, all) = self
            .tries(&now, repo_p, &self.worktrees.branch_of(&now.id), &mark)
            .await?;
        if failed >= MAX_FIXES || all >= MAX_ROUNDS {
            return Ok(false);
        }
        let opts = self.worktrees.git_options(repo_p);
        let at = Box::pin(git_ok(repo_p, &["rev-parse", "--short=12", &onto], &opts)).await?;
        let files = files.join(", ");
        let log = format!(
            "{mark} the PR below it was merged, and it conflicts with {into} in {files}; sent back to its agent ({} of {MAX_FIXES}){AT_BASE}{at}",
            failed + 1
        );
        let id = &now.id;
        let remote = self.worktrees.remote_name(repo_p).await;
        let note = format!(
            "[capi] Task {} \"{}\" was done. The PR of \"{}\", which its own PR is stacked on, was merged, and now this branch conflicts with {into} in {files}. The task is open again; resolving this is your job. Run `git fetch {remote} {into}` and `git merge {onto}`, fix every conflicted file so that both sides' work survives (see what landed with `git log HEAD..{onto}` and `git diff HEAD...{onto}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it, and never force a push. Then run the task's checks again, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`. Quoll updates the PR when it is done.\n\nAsk (`capi ask create`) only if you cannot tell what is right.",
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
            && is_task_branch(goes_to)
            && self.pr_of(repo_p, goes_to, "merged").await?.is_some())
    }

    pub(super) async fn point_at(
        &self,
        task: &Task,
        repo_p: &Path,
        on: &Base,
        url: &str,
    ) -> Result<(), CaptainError> {
        // It said that it is stacked on that one. Before it goes against `base`: an order to merge it
        // waits for that, and is carried out at once.
        self.refresh_text(task, repo_p, on, url).await;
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
        self.note(
            &task.id,
            format!("The PR below was merged: {url} now has {base} merged in and goes against it."),
        )
    }
}
