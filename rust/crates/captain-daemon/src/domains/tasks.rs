//! Task, plan and comment methods (§5.2, §19): core commands with the daemon's own checks around
//! them (where a tree runs, agent limits, leaders and their own plans), and what a delete or an
//! archive leaves to do on disk.

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::comments::{ReplyParams, ThreadIdParams};
use captain_core::domains::plans::SetProseParams;
use captain_core::domains::tasks::{
    AddDepParams, ApproveParams, DeleteParams, HistoryParams, IdParams, LogParams, MoveParams,
    TaskTreeParams, UpdateParams,
};
use captain_core::{
    AddCommentParams, AskListParams, AskState, CommentListParams, CreateAskParams,
    TaskCreateParams, TaskPhase,
};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::cleanup::{self, Cleanup};
use super::git::{RepoOf, Worktrees, branch_target};
use super::limits::Limiter;
use crate::domain::{Call, Domain, Registry};
use crate::run_control::StopOptions;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug)]
pub struct Tasks {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    limits: Arc<Limiter>,
}

#[derive(Debug, Deserialize)]
pub struct IdOnly {
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveParams {
    pub id: String,
    pub force: Option<bool>,
    pub stop_runs: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRequest {
    pub id: String,
    pub force: Option<bool>,
    pub delete_branches: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskIdParam {
    pub task_id: String,
}

#[derive(Debug, Deserialize)]
pub struct PathsParam {
    pub paths: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteOut {
    pub tasks: i64,
    pub runs: i64,
    pub bytes_freed: u64,
    pub dirty_worktrees: Vec<String>,
    pub unmerged_branches: Vec<String>,
    pub open_prs: Vec<String>,
    pub repo: Option<String>,
    pub dir: Option<String>,
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, CaptainError> {
    serde_json::to_value(v).map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
}

fn forbidden(msg: &str, hint: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, msg).with_hint(hint)
}

impl Tasks {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        limits: Arc<Limiter>,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            worktrees,
            limits,
        })
    }

    fn phase_of(&self, id: &str) -> Result<TaskPhase, CaptainError> {
        Ok(self.store.query(|c| c.task_get(id))?.task.task.phase)
    }

    pub async fn create(
        &self,
        mut p: TaskCreateParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        // A repository that is not there fails now, not when the first worker starts.
        if p.parent_id.is_none()
            && let Some(repo) = &p.repo
        {
            self.worktrees.resolve_repo(Some(repo)).await?;
        }
        // What Captain plans is a plan until the person approves it (Luke 12/16): that holds
        // under an approved task too (12/17). Captain asks for `approved` itself when it judges
        // the work simple enough. Leaders' and the person's tasks join their parent's phase.
        if call.caller.kind == Role::Captain && p.phase.is_none() {
            p.phase = Some(TaskPhase::Draft);
        }
        let parent_phase = match &p.parent_id {
            Some(pid) => Some(self.phase_of(pid)?),
            None => None,
        };
        if !call.opts.dry_run {
            let draft =
                p.option == Some(true) || p.phase.or(parent_phase) == Some(TaskPhase::Draft);
            self.limits
                .create_task(&call.caller, p.parent_id.as_deref(), &self.store, draft)?;
        }
        // Runnable work must know where it runs (§15.2); a draft may settle it before approval.
        match &p.parent_id {
            None => {
                if p.phase.unwrap_or(TaskPhase::Approved) == TaskPhase::Approved && p.repo.is_none()
                {
                    self.worktrees
                        .require_repo(RepoOf::New {
                            title: &p.title,
                            repo: None,
                            no_repo: p.no_repo == Some(true),
                        })
                        .await?;
                }
            }
            Some(pid) => {
                if p.phase.or(parent_phase) == Some(TaskPhase::Approved) {
                    self.worktrees.require_repo(RepoOf::Task(pid)).await?;
                }
            }
        }
        let out = self.store.command(call, |c, ctx| c.task_create(ctx, &p))?;
        to_json(&out)
    }

    pub async fn update(&self, p: UpdateParams, call: &Call) -> Result<Value, CaptainError> {
        if let Some(Some(repo)) = &p.patch.repo {
            self.worktrees.resolve_repo(Some(repo)).await?;
        }
        // Taking an approved tree's place away (back to the workspace) must still leave it one.
        let repo_cleared = matches!(p.patch.repo, Some(None));
        if repo_cleared || p.patch.no_repo == Some(false) {
            let task = self.store.query(|c| c.task_get(&p.id))?.task.task;
            if task.parent_id.is_none() && task.phase == TaskPhase::Approved {
                let repo = if repo_cleared {
                    None
                } else {
                    task.repo.clone()
                };
                let no_repo =
                    p.patch
                        .no_repo
                        .unwrap_or(if repo_cleared { false } else { task.no_repo });
                self.worktrees
                    .require_repo(RepoOf::New {
                        title: &task.title,
                        repo: repo.as_deref(),
                        no_repo,
                    })
                    .await?;
            }
        }
        let out = self.store.command(call, |c, ctx| c.task_update(ctx, &p))?;
        // `changed` is core's own; the protocol result is the task alone (TS strips it).
        Ok(json!({ "task": out.task }))
    }

    pub fn commits(&self, id: &str) -> Result<Value, CaptainError> {
        let task = self.store.query(|c| c.task_get(id))?.task.task;
        let wt = self.store.query(|c| c.worktree_for_task(&task.id))?;
        let items = self.store.query(|c| c.task_commits(&task.id))?;
        Ok(json!({
            "branch": wt.as_ref().map(|w| w.branch.clone()),
            "baseSha": wt.as_ref().map(|w| w.base_sha.clone()),
            "mergedSha": wt.as_ref().and_then(|w| w.merged_sha.clone()),
            "items": items.iter().map(|c| json!({
                "sha": c.sha, "runId": c.run_id, "createdAt": c.created_at,
            })).collect::<Vec<_>>(),
        }))
    }

    /// A leader approves drafts below its task, never its own plan: the top-level plan stays a
    /// person's call (or Captain's on their behalf).
    fn refuse_own(&self, call: &Call, target: &str, picking: bool) -> Result<(), CaptainError> {
        let Some(own) = call
            .caller
            .run
            .as_ref()
            .and_then(|r| r.task_id.clone())
            .filter(|_| call.caller.kind == Role::Leader)
        else {
            return Ok(());
        };
        let task = self.store.query(|c| c.task_get(target))?.task.task;
        if picking && task.parent_id.as_deref() == Some(own.as_str()) {
            return Err(forbidden(
                "plan.pick: the options for your own task are the user\u{2019}s to pick",
                "ask the user (capi ask new) to pick one",
            ));
        }
        if !picking && task.id == own {
            return Err(forbidden(
                "plan.approve: a leader approves drafts below its task, not its own plan",
                "ask the user (capi ask new) to approve this plan",
            ));
        }
        Ok(())
    }

    pub async fn approve(&self, p: ApproveParams, call: &Call) -> Result<Value, CaptainError> {
        self.refuse_own(call, &p.id, false)?;
        // Approval makes the tree runnable: settle its repository now, not at its first start.
        self.worktrees.require_repo(RepoOf::Task(&p.id)).await?;
        let out = self.store.command(call, |c, ctx| c.plan_approve(ctx, &p))?;
        to_json(&out)
    }

    /// `--stop-runs`: stop every active run in the subtree before archiving it.
    async fn stop_subtree_runs(&self, id: &str) -> Result<(), CaptainError> {
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(id.to_owned()),
                depth: Some(32),
                include_archived: Some(true),
            })
        })?;
        let ids: std::collections::HashSet<String> =
            tree.nodes.into_iter().map(|n| n.task.id).collect();
        for r in self.store.query(captain_core::Core::runs_active)? {
            if r.run.task_id.as_ref().is_some_and(|t| ids.contains(t)) {
                self.rt
                    .run_control()
                    .stop_run(&r.run.id, StopOptions::default())
                    .await?;
            }
        }
        Ok(())
    }

    /// §5.9: live runs block it (core checks); dirty worktrees block it unless --force.
    pub async fn archive(&self, p: ArchiveParams, call: &Call) -> Result<Value, CaptainError> {
        let dry = call.opts.dry_run;
        if p.stop_runs == Some(true) && !dry {
            self.stop_subtree_runs(&p.id).await?;
        }
        let state = self.worktrees.inspect(&p.id).await?;
        Worktrees::refuse_dirty(&state, p.force == Some(true))?;
        let mut extra = Map::new();
        if let Some(f) = p.force {
            extra.insert("force".into(), json!(f));
        }
        if let Some(s) = p.stop_runs {
            extra.insert("stopRuns".into(), json!(s));
        }
        let core_p = IdParams { id: p.id, extra };
        let archived = self
            .store
            .command(call, |c, ctx| c.task_archive(ctx, &core_p))?
            .archived
            .len();
        let removed = if dry {
            state.live.len()
        } else {
            self.worktrees
                .remove_subtree(&state, p.force == Some(true))
                .await?
        };
        Ok(json!({ "archived": archived, "worktreesRemoved": removed }))
    }

    /// §5.9: core deletes rows and purges events in one transaction; directories and branches go
    /// after.
    pub async fn delete(&self, p: DeleteRequest, call: &Call) -> Result<DeleteOut, CaptainError> {
        let dry = call.opts.dry_run;
        let mut state = self.worktrees.inspect(&p.id).await?;
        // Which repository it is matters when the workspace holds many (Luke's ~/repos). Read
        // before the delete: afterwards the task is gone.
        let repo = match &state.repo {
            Some(r) => Some(r.clone()),
            None => self.worktrees.repo_of_tree(&p.id).await?,
        };
        let dir = self.worktrees.plain_path_of(&p.id)?;
        // A tree without a repository keeps its work only in its directory (§15.2): files there
        // count like uncommitted work.
        if let Some(plain) = state
            .plain
            .clone()
            .filter(|pl| !pl.files.is_empty() && !self.worktrees.is_persons(Path::new(&pl.path)))
        {
            state.dirty.push(plain);
        }
        if !dry {
            Worktrees::refuse_dirty(&state, p.force == Some(true))?;
        }
        // Branches only with --delete-branches, merged ones too: the repository is the person's
        // (Luke's ~/repos), and a failed `git branch -D` (say, on a branch checked out there) left
        // a cleanup job needing attention after a plain delete (12/19).
        let all_branches = p.delete_branches == Some(true);
        let branches: Vec<String> = if all_branches {
            state
                .merged
                .iter()
                .chain(&state.unmerged)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        // Trials go with their task (§21.6): every variant's worktree, and its branch, which only
        // ever held an experiment.
        let trials = self.trials_in(&p.id)?;
        let trial_repo = match (&state.repo, trials.is_empty()) {
            (Some(r), _) => Some(r.clone()),
            (None, false) => self.worktrees.repo_for(Some(&p.id)).await.ok(),
            (None, true) => None,
        };
        let core_p = DeleteParams {
            id: p.id.clone(),
            delete_branches: Some(
                branches
                    .iter()
                    .map(|b| branch_target(state.repo.as_deref(), b))
                    .chain(
                        trials
                            .iter()
                            .map(|(_, b)| branch_target(trial_repo.as_deref(), b)),
                    )
                    .collect(),
            ),
            extra: Map::new(),
        };
        let r = self
            .store
            .command(call, |c, ctx| c.task_delete(ctx, &core_p))?;
        let runs_dir = &self.rt.config.runs_dir;
        let bytes_freed = cleanup::bytes_of(&r.log_paths, runs_dir);
        if !dry {
            // Before the job: git refuses to delete a branch a worktree still has checked out.
            // Their rows are gone now, so these are found through the repository, not pinned by
            // row (`remove` does that).
            for (path, _) in &trials {
                let path = Path::new(path);
                if path.exists()
                    && let Err(e) = self.worktrees.remove(path, true).await
                {
                    tracing::warn!(path = %path.display(), error = %e, "trial worktree not removed");
                }
            }
            if let Some(job) = &r.cleanup_job_id {
                cleanup::run_cleanups(&self.store, &self.worktrees, runs_dir, Some(job)).await?;
            }
            if let Some(plain) = state
                .plain
                .as_ref()
                .filter(|pl| !self.worktrees.is_persons(Path::new(&pl.path)))
            {
                self.worktrees.remove_plain(Path::new(&plain.path)).await?;
            }
        }
        Ok(DeleteOut {
            tasks: r.tasks,
            runs: r.runs,
            bytes_freed,
            dirty_worktrees: state.dirty.iter().map(|d| d.path.clone()).collect(),
            unmerged_branches: if all_branches {
                Vec::new()
            } else {
                state.unmerged
            },
            open_prs: Vec::new(),
            repo,
            dir,
        })
    }

    pub fn orphans(&self) -> Result<Value, CaptainError> {
        Ok(json!({
            "runDirs": cleanup::orphan_run_dirs(&self.store, &self.rt.config.runs_dir),
            "worktrees": self.worktrees.orphans()?,
        }))
    }

    pub async fn remove_orphans(&self, paths: Vec<String>) -> Result<Value, CaptainError> {
        let mut removed = Vec::new();
        let mut skipped = Vec::new();
        for path in paths {
            let p = Path::new(&path);
            let ok = cleanup::remove_orphan_run_dir(&self.store, &self.rt.config.runs_dir, p)
                || self.worktrees.remove_orphan(p).await?;
            if ok {
                removed.push(path);
            } else {
                skipped.push(path);
            }
        }
        Ok(json!({ "removed": removed, "skipped": skipped }))
    }

    /// Every trial variant's (worktree path, branch) in a task's subtree. Trials are few, so a
    /// walk up from each one is cheaper than listing the subtree.
    fn trials_in(&self, task_ref: &str) -> Result<Vec<(String, String)>, CaptainError> {
        use crate::permissions::ScopeLookup;
        let root = self.store.task(task_ref)?.id;
        let all = self
            .store
            .query(|c| c.trial_list(&captain_core::domains::trials::TrialListParams::default()))?;
        let mut out = Vec::new();
        for t in all {
            let mut cur = Some(t.trial.task_id.clone());
            let mut inside = false;
            while let Some(id) = cur {
                if id == root {
                    inside = true;
                    break;
                }
                cur = self.store.task(&id).ok().and_then(|x| x.parent_id);
            }
            if inside {
                out.extend(t.variants.into_iter().map(|v| (v.worktree_path, v.branch)));
            }
        }
        Ok(out)
    }

    /// Startup after recovery: the cleanup jobs a crash left pending (§5.9 step 3), then the
    /// orphan scan (step 4), which lists and asks but never deletes.
    pub async fn run_pending_cleanups(&self) -> Result<(), CaptainError> {
        cleanup::run_cleanups(&self.store, &self.worktrees, &self.rt.config.runs_dir, None).await?;
        self.report_orphans()
    }

    /// One open ask at a time says what was found; the person removes what they confirm with
    /// `capi orphans remove`.
    pub fn report_orphans(&self) -> Result<(), CaptainError> {
        let mut all = cleanup::orphan_run_dirs(&self.store, &self.rt.config.runs_dir);
        all.extend(self.worktrees.orphans()?);
        if all.is_empty() {
            return Ok(());
        }
        tracing::warn!(orphans = ?all, "orphans found");
        let open = self.store.query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                limit: Some(1000),
                ..AskListParams::default()
            })
        })?;
        if open.items.iter().any(|a| a.body.starts_with(ORPHAN_ASK)) {
            return Ok(());
        }
        let mut shown: Vec<String> = all.iter().take(20).map(|p| format!("- {p}")).collect();
        if all.len() > 20 {
            shown.push(format!("- … and {} more", all.len() - 20));
        }
        let p = CreateAskParams {
            body: format!(
                "{ORPHAN_ASK} ({}):\n{}\n\nNothing was deleted. Check them, then `capi orphans list` and `capi orphans remove --params '{{\"paths\":[…]}}' --yes` for the ones to go.",
                all.len(),
                shown.join("\n")
            ),
            task_id: None,
            run_id: None,
            kind: None,
            route_to: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }

    #[must_use]
    pub fn cleanup(&self) -> Cleanup {
        Cleanup {
            store: Arc::clone(&self.store),
            worktrees: Arc::clone(&self.worktrees),
            runs_dir: self.rt.config.runs_dir.clone(),
        }
    }
}

const ORPHAN_ASK: &str = "Captain found files no task or run accounts for";

macro_rules! sync_cmd {
    ($reg:expr, $me:expr, $method:literal, $p:ty, $f:ident) => {{
        let me = Arc::clone(&$me);
        $reg.sync($method, move |p: $p, call: &Call| {
            me.store.command(call, |c, ctx| c.$f(ctx, &p))
        })?;
    }};
}

macro_rules! async_method {
    ($reg:expr, $me:expr, $method:literal, |$me2:ident, $p:ident : $pt:ty, $call:ident| $body:expr) => {{
        let outer = Arc::clone(&$me);
        $reg.method($method, move |$p: $pt, $call: Call| {
            let $me2 = Arc::clone(&outer);
            async move { $body }
        })?;
    }};
}

impl Domain for Tasks {
    fn name(&self) -> &'static str {
        "tasks"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        async_method!(reg, self, "task.create", |me, p: TaskCreateParams, call| me
            .create(p, &call)
            .await);
        let me = Arc::clone(&self);
        reg.sync("task.get", move |p: IdOnly, _: &Call| {
            me.store.query(|c| c.task_get(&p.id))
        })?;
        let me = Arc::clone(&self);
        reg.sync("task.tree", move |p: TaskTreeParams, _: &Call| {
            me.store.query(|c| c.task_tree(&p))
        })?;
        async_method!(reg, self, "task.update", |me, p: UpdateParams, call| me
            .update(p, &call)
            .await);
        sync_cmd!(reg, self, "task.move", MoveParams, task_move);
        let me = Arc::clone(&self);
        reg.sync("task.addDep", move |p: AddDepParams, call: &Call| {
            // `added` is core's own; the protocol result is the dep alone (TS strips it).
            let out = me.store.command(call, |c, ctx| c.task_add_dep(ctx, &p))?;
            Ok(serde_json::json!({ "dep": out.dep }))
        })?;
        sync_cmd!(reg, self, "task.removeDep", AddDepParams, task_remove_dep);
        sync_cmd!(reg, self, "task.log", LogParams, task_log);
        let me = Arc::clone(&self);
        reg.sync("task.history", move |p: HistoryParams, _: &Call| {
            me.store.query(|c| c.task_history(&p))
        })?;
        let me = Arc::clone(&self);
        reg.sync("task.commits", move |p: IdOnly, _: &Call| me.commits(&p.id))?;
        let me = Arc::clone(&self);
        reg.sync("task.brief", move |p: IdOnly, _: &Call| {
            me.store.query(|c| c.task_brief(&p.id))
        })?;
        async_method!(reg, self, "task.archive", |me, p: ArchiveParams, call| me
            .archive(p, &call)
            .await);
        let me = Arc::clone(&self);
        reg.sync("task.unarchive", move |p: IdOnly, call: &Call| {
            let core_p = IdParams::new(p.id);
            let out = me
                .store
                .command(call, |c, ctx| c.task_unarchive(ctx, &core_p))?;
            Ok(json!({ "restored": out.restored.len() }))
        })?;
        async_method!(reg, self, "task.delete", |me, p: DeleteRequest, call| me
            .delete(p, &call)
            .await);

        async_method!(reg, self, "plan.approve", |me, p: ApproveParams, call| me
            .approve(p, &call)
            .await);
        let me = Arc::clone(&self);
        reg.sync("plan.get", move |p: IdOnly, _: &Call| {
            me.store.query(|c| c.plan_get(&p.id))
        })?;
        sync_cmd!(reg, self, "plan.setProse", SetProseParams, plan_set_prose);
        let me = Arc::clone(&self);
        reg.sync("plan.pick", move |p: ApproveParams, call: &Call| {
            me.refuse_own(call, &p.id, true)?;
            me.store.command(call, |c, ctx| c.plan_pick(ctx, &p))
        })?;

        sync_cmd!(reg, self, "comment.add", AddCommentParams, comment_add);
        sync_cmd!(reg, self, "comment.reply", ReplyParams, comment_reply);
        sync_cmd!(
            reg,
            self,
            "comment.resolve",
            ThreadIdParams,
            comment_resolve
        );
        sync_cmd!(reg, self, "comment.reopen", ThreadIdParams, comment_reopen);
        let me = Arc::clone(&self);
        reg.sync("comment.list", move |p: CommentListParams, _: &Call| {
            Ok(json!({ "threads": me.store.query(|c| c.comment_list(&p))? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("verdict.list", move |p: TaskIdParam, _: &Call| {
            Ok(json!({ "items": me.store.query(|c| c.verdict_list(&p.task_id))? }))
        })?;

        async_method!(
            reg,
            self,
            "system.repos",
            |me, _p: super::system::Empty, _call| Ok::<_, CaptainError>(me.worktrees.repos().await)
        );
        let me = Arc::clone(&self);
        reg.sync(
            "system.orphans",
            move |_: super::system::Empty, _: &Call| me.orphans(),
        )?;
        async_method!(
            reg,
            self,
            "system.removeOrphans",
            |me, p: PathsParam, _call| me.remove_orphans(p.paths).await
        );
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use std::path::Path;

    use captain_core::RunRole;
    use captain_protocol::ErrorCode;
    use serde_json::json;

    use crate::domain::CallOptions;
    use crate::testkit::{Harness, commit_file};

    #[tokio::test]
    async fn create_needs_a_place_to_run() {
        // §15.2 / PR #155: a workspace that is not a repository needs --repo or --no-repo.
        let h = Harness::new(false).await;
        let e = h
            .user("task.create", json!({"title": "x"}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
        assert!(e.hint.unwrap().contains("--no-repo"));
        let t = h
            .ok("task.create", json!({"title": "x", "noRepo": true}))
            .await;
        assert_eq!(t["task"]["noRepo"], true);
        // A draft may settle it later; approving it then names the fix.
        let d = h
            .ok("task.create", json!({"title": "d", "phase": "draft"}))
            .await;
        let id = d["task"]["id"].as_str().unwrap();
        let v = d["task"]["version"].as_i64().unwrap();
        let e = h
            .user("plan.approve", json!({"id": id, "expectVersion": v}))
            .await
            .unwrap_err();
        assert!(e.hint.unwrap().contains(&format!("capi task set {id}")));
        let e = h
            .user("task.create", json!({"title": "y", "repo": "nope"}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
    }

    #[tokio::test]
    async fn captain_plans_drafts_and_leaders_cannot_approve_their_own() {
        let h = Harness::new(true).await;
        let captain = h.agent(RunRole::Captain, None);
        let t = h
            .call_as(
                &captain,
                "task.create",
                json!({"title": "plan", "brief": "do it", "acceptance": "it is done"}),
                CallOptions::default(),
            )
            .await
            .unwrap();
        assert_eq!(
            t["task"]["phase"], "draft",
            "Luke 12/16: Captain's tree is a plan"
        );
        let root = t["task"]["id"].as_str().unwrap().to_owned();
        let v = t["task"]["version"].as_i64().unwrap();
        let leader = h.agent(RunRole::Leader, Some(&root));
        let e = h
            .call_as(
                &leader,
                "plan.approve",
                json!({"id": root, "expectVersion": v}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
        let ok = h
            .ok("plan.approve", json!({"id": root, "expectVersion": v}))
            .await;
        assert_eq!(ok["task"]["phase"], "approved");
    }

    #[tokio::test]
    async fn agents_are_limited_in_depth() {
        let h = Harness::new(true).await;
        let mut parent = h.ok("task.create", json!({"title": "0"})).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        for i in 1..5 {
            parent = h
                .ok(
                    "task.create",
                    json!({"title": format!("{i}"), "parentId": parent}),
                )
                .await["task"]["id"]
                .as_str()
                .unwrap()
                .to_owned();
        }
        let leader = h.agent(RunRole::Leader, Some(&parent));
        let e = h
            .call_as(
                &leader,
                "task.create",
                json!({"title": "deep", "parentId": parent}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
        assert_eq!(e.data.unwrap()["limit"], "maxTreeDepth");
    }

    #[tokio::test]
    async fn archive_refuses_dirty_worktrees_and_delete_cleans_up() {
        let h = Harness::new(true).await;
        let t = h.ok("task.create", json!({"title": "root"})).await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        std::fs::write(Path::new(&w.path).join("wip.txt"), "x").unwrap();
        let e = h.user("task.archive", json!({"id": id})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
        assert_eq!(e.data.unwrap()["dirtyWorktrees"][0]["files"][0], "wip.txt");
        commit_file(Path::new(&w.path), "wip.txt", "x");
        let a = h.ok("task.archive", json!({"id": id})).await;
        assert_eq!(a, json!({"archived": 1, "worktreesRemoved": 1}));
        assert!(!Path::new(&w.path).exists());
        h.ok("task.unarchive", json!({"id": id})).await;
        // Unmerged branch: kept unless asked.
        let dry = h
            .call_as(
                &crate::caller::Caller::user(),
                "task.delete",
                json!({"id": id}),
                CallOptions {
                    dry_run: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(dry["unmergedBranches"], json!([format!("captain/{id}")]));
        let d = h
            .ok("task.delete", json!({"id": id, "deleteBranches": true}))
            .await;
        assert_eq!(d["tasks"], 1);
        assert!(h.store.query(|c| c.task_get(&id)).is_err());
        let branches = crate::testkit::sh_git(&h.ws, &["branch", "--list", "captain/*"]);
        assert!(branches.is_empty(), "{branches}");
    }

    #[tokio::test]
    async fn delete_takes_its_trials_worktrees_and_branches() {
        use captain_core::domains::trials::{CreateTrialParams, NewTrialVariant};
        let h = Harness::new(true).await;
        let t = h.ok("task.create", json!({"title": "leaf"})).await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let base = crate::testkit::sh_git(&h.ws, &["rev-parse", "HEAD"]);
        let mut variants = Vec::new();
        for k in [1, 2] {
            let path = format!("{}-try-{k}", h.domains.worktrees.path_for(&id));
            let branch = format!("captain/{id}-try-{k}");
            crate::testkit::sh_git(
                &h.ws,
                &["worktree", "add", "-q", "-b", &branch, &path, &base],
            );
            std::fs::write(Path::new(&path).join("wip.txt"), "x").unwrap();
            variants.push(NewTrialVariant {
                model: "haiku".into(),
                effort: None,
                branch,
                worktree_path: path,
            });
        }
        let p = CreateTrialParams {
            task_id: id.clone(),
            brief_snapshot: "b".into(),
            brief_hash: "h".into(),
            base_sha: base,
            budget_usd: 1.0,
            verifier_model: "haiku".into(),
            variants: variants.clone(),
            id: None,
        };
        h.store
            .command_as("user", |c, ctx| c.trial_create(ctx, &p))
            .unwrap();
        // Live variants are not orphans.
        assert!(h.domains.worktrees.orphans().unwrap().is_empty());
        h.ok("task.delete", json!({"id": id})).await;
        for v in &variants {
            assert!(!Path::new(&v.worktree_path).exists(), "{}", v.worktree_path);
        }
        let branches = crate::testkit::sh_git(&h.ws, &["branch", "--list", "captain/*"]);
        assert!(branches.is_empty(), "{branches}");
        let stats = h.ok("trial.stats", json!({"since": "30d"})).await;
        assert_eq!(stats, json!({"groups": []}));
    }

    #[tokio::test]
    async fn comments_plan_and_commits_answer_in_protocol_shape() {
        let h = Harness::new(true).await;
        let t = h
            .ok(
                "task.create",
                json!({"title": "root", "brief": "do the thing"}),
            )
            .await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let c = h
            .ok("comment.add", json!({"taskId": id, "field": "brief", "quote": "the thing", "body": "which thing?"}))
            .await;
        let thread = c["thread"]["id"].as_str().unwrap().to_owned();
        h.ok(
            "comment.reply",
            json!({"threadId": thread, "body": "this one"}),
        )
        .await;
        h.ok("comment.resolve", json!({"threadId": thread})).await;
        let l = h.ok("comment.list", json!({"rootId": id})).await;
        assert_eq!(l["threads"][0]["state"], "resolved");
        h.ok("plan.get", json!({"id": id})).await;
        let commits = h.ok("task.commits", json!({"id": id})).await;
        assert_eq!(commits["items"], json!([]));
        h.ok("verdict.list", json!({"taskId": id})).await;
        let repos = h.ok("system.repos", json!({})).await;
        assert_eq!(repos["workspaceIsRepo"], true);
        let o = h.ok("system.orphans", json!({})).await;
        assert_eq!(o, json!({"runDirs": [], "worktrees": []}));
    }

    #[tokio::test]
    async fn startup_asks_once_about_orphans_and_deletes_nothing() {
        let h = Harness::new(true).await;
        let stray =
            h.rt.config
                .runs_dir
                .join("r_0123456789abcdef0123456789abcdef");
        std::fs::create_dir_all(&stray).unwrap();
        h.domains.tasks.run_pending_cleanups().await.unwrap();
        h.domains.tasks.run_pending_cleanups().await.unwrap();
        let asks = h
            .store
            .query(|c| c.ask_list(&captain_core::AskListParams::default()))
            .unwrap()
            .items;
        assert_eq!(asks.len(), 1);
        assert!(asks[0].body.starts_with(super::ORPHAN_ASK));
        assert!(asks[0].body.contains(stray.to_str().unwrap()));
        assert!(stray.exists());
    }
}
