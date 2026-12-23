//! Task, plan and comment methods (§5.2, §19): core commands with the daemon's own checks around
//! them (where a tree runs, agent limits, leaders and their own plans), and what a delete or an
//! archive leaves to do on disk.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::domains::comments::{ReplyParams, ThreadIdParams};
use captain_core::domains::plans::{SetPartsParams, SetProseParams};
use captain_core::domains::tasks::{
    AddDepParams, ApproveParams, DeleteParams, HistoryParams, LogParams, UpdateParams,
};
use captain_core::{
    AddCommentParams, AskListParams, AskState, CommentListParams, CreateAskParams, Task,
    TaskCreateParams, TaskIntent, TaskPhase,
};
use captain_protocol::{AskReason, CaptainError, ErrorCode, Role};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::cleanup::{self, Cleanup};
use super::git::{RepoOf, StillShips, Worktrees, branch_target};
use super::limits::Limiter;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::events::Committed;
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug)]
pub struct Tasks {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    limits: Arc<Limiter>,
    sub: Mutex<Option<Subscription>>,
    asked: new_tree::Asked,
    untold: reworded::Untold,
}

#[derive(Debug, Deserialize)]
pub struct IdOnly {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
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
    pub still_ships: Option<StillShips>,
}

fn to_json<T: Serialize>(v: &T) -> Result<Value, CaptainError> {
    serde_json::to_value(v).map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
}

/// Core's hint names `--stop-runs`, which only an archive takes; a delete has no such option.
fn live_runs_hint(e: CaptainError) -> CaptainError {
    let hint = e.body.hint.as_deref().unwrap_or_default();
    if !hint.contains("--stop-runs") {
        return e;
    }
    e.with_hint(
        "stop them first: `capi run stop <run> --yes`, or `capi task archive <task> --stop-runs --yes`",
    )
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
            sub: Mutex::new(None),
            asked: new_tree::Asked::default(),
            untold: reworded::Untold::default(),
        })
    }

    /// An agent may point a tree only at a repository under the workspace (Luke 12/19): `git
    /// worktree add` runs the repository's own filters and hooks as the person. Anything else
    /// becomes a Needs-you ask for the person, and the call is refused. The person is not limited
    /// here; Captain's home is refused to everyone.
    async fn guard_repo(
        &self,
        call: &Call,
        task: Option<&Task>,
        repo: &str,
    ) -> Result<(), CaptainError> {
        self.worktrees.refuse_home(repo)?;
        if call.caller.kind == Role::User {
            return Ok(());
        }
        if repo.chars().any(char::is_control) {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "repo is a directory path, without control characters",
            ));
        }
        let Some(real) = self.worktrees.outside_for_agent(repo).await? else {
            return Ok(());
        };
        let ws = self.worktrees.workspace().display().to_string();
        let msg = format!(
            "{} is outside the workspace ({ws}): only the user points a task there",
            real.display()
        );
        let Some(task) = task else {
            return Err(forbidden(
                &msg,
                "create the task without repo (as a draft), then `capi task set <id> --repo <path>` asks the user in Needs you",
            ));
        };
        if task.parent_id.is_some() {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "a subtask works in its tree\u{2019}s repository; set repo on the top-level task",
            ));
        }
        let ask_id = if call.opts.dry_run {
            None
        } else {
            Some(self.ask_for_repo(&call.caller, task, &real)?)
        };
        let hint = ask_id.as_deref().map_or_else(
            || "asks the user in Needs you when run for real".to_owned(),
            |id| {
                format!(
                    "asked the user in Needs you (ask {}): the repo is set if they allow it; nothing else in this call was applied",
                    short_id(id)
                )
            },
        );
        let mut e = forbidden(&msg, &hint);
        if let Some(id) = ask_id {
            e = e.with_data(json!({ "askId": id }));
        }
        Err(e)
    }

    /// Bus listener, under the store lock: picks the person's answers and handles them after.
    fn on_committed(self: &Arc<Self>, batch: &Committed) {
        self.on_reworded(batch);
        let ids: Vec<String> = batch
            .0
            .iter()
            .filter(|e| {
                e.entity == "ask"
                    && e.json.get("type").and_then(Value::as_str) == Some("ask.answered")
                    && e.json.get("actor").and_then(Value::as_str) == Some("user")
            })
            .map(|e| e.entity_id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            for id in ids {
                if let Err(e) = me.on_repo_answer(&id).await {
                    tracing::warn!(ask = id, error = %e, "could not handle a repo ask");
                }
            }
        });
    }

    fn phase_of(&self, id: &str) -> Result<TaskPhase, CaptainError> {
        Ok(self.store.query(|c| c.task_get(id))?.task.task.phase)
    }

    pub async fn create(
        &self,
        mut p: TaskCreateParams,
        call: &Call,
    ) -> Result<Value, CaptainError> {
        input::new_task(&mut p, call.caller.kind)?;
        // A repository that is not there fails now, not when the first worker starts.
        if p.parent_id.is_none()
            && let Some(repo) = &p.repo
        {
            self.guard_repo(call, None, repo).await?;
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
        // Under a draft, work is part of a plan nobody approved yet: an approved subtask there ran
        // at once (desktop acceptance 12/20, a leader refused plan.approve went round it this way).
        if parent_phase == Some(TaskPhase::Draft)
            && p.phase == Some(TaskPhase::Approved)
            && let Some(pid) = &p.parent_id
        {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!(
                    "task {} is a draft: a subtask under it is part of a plan the person has not approved",
                    short_id(pid)
                ),
            )
            .with_hint(
                "leave --phase off (the subtask joins the draft); the plan runs once the person approves it",
            ));
        }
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
        self.ask_which_tree(&p, call).await?;
        let out = self.store.command(call, |c, ctx| c.task_create(ctx, &p))?;
        to_json(&out)
    }

    pub async fn update(&self, mut p: UpdateParams, call: &Call) -> Result<Value, CaptainError> {
        let id = p.id.clone();
        input::changed_task(&mut p, call.caller.kind, || {
            Ok(self.store.query(|c| c.task_get(&id))?.task.task)
        })?;
        if let Some(Some(repo)) = &p.patch.repo {
            let task = self.store.query(|c| c.task_get(&p.id))?.task.task;
            if task.repo.as_deref() != Some(repo.as_str()) {
                self.guard_repo(call, Some(&task), repo).await?;
            }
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
        if p.patch.intent.is_some() {
            decided::refuse_while_stopping(&self.rt, &call.caller)?;
        }
        let ships = if p.patch.intent == Some(TaskIntent::Cancelled) {
            self.worktrees.still_ships(&p.id).await?
        } else {
            None
        };
        let out = self.store.command(call, |c, ctx| {
            decided::refuse_undoing(c, &call.caller, &p.id, p.patch.intent)?;
            c.task_update(ctx, &p)
        })?;
        // `changed` is core's own; the protocol result is the task alone (TS strips it).
        let mut reply = json!({ "task": out.task });
        if let Some(s) = ships {
            if !call.opts.dry_run {
                self.worktrees
                    .note_still_ships(&out.task.title, "cancelled", &s);
            }
            reply["stillShips"] = to_json(&s)?;
        }
        Ok(reply)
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
                "ask the person to pick one: capi ask create \"<question>\" --route-to user",
            ));
        }
        if !picking && task.id == own {
            return Err(forbidden(
                "plan.approve: a leader approves drafts below its task, not its own plan",
                "ask the person to approve it: capi ask create \"<question>\" --route-to user",
            ));
        }
        // A leader still writing its draft tree's plan (Luke 12/21) approves nothing in it: the
        // person approves the whole plan at once.
        if !picking && self.store.query(|c| c.task_get(&own))?.task.task.phase == TaskPhase::Draft {
            return Err(forbidden(
                "plan.approve: your task's plan is not approved yet; the person approves it whole",
                "submit it for review: capi plan submit <your task>",
            ));
        }
        Ok(())
    }

    pub async fn approve(&self, p: ApproveParams, call: &Call) -> Result<Value, CaptainError> {
        self.refuse_own(call, &p.id, false)?;
        if let Some(run) = self
            .store
            .query(|c| super::plans::running_check(c, &p.id))?
        {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "plan.approve: a plan check of this tree is still running; its findings would land on a plan already running",
            )
            .with_hint(format!(
                "approve once it reports (usually a few minutes), or stop it first: capi run stop {}",
                short_id(&run)
            )));
        }
        // Approval makes the tree runnable: settle its repository now, not at its first start.
        self.worktrees.require_repo(RepoOf::Task(&p.id)).await?;
        let out = self.store.command(call, |c, ctx| c.plan_approve(ctx, &p))?;
        to_json(&out)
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
        let title = self.store.query(|c| c.task_get(&p.id))?.task.task.title;
        let still_ships = self.worktrees.still_ships(&p.id).await?;
        // A tree without a repository keeps its work only in its directory (§15.2): files there
        // count like uncommitted work.
        if let Some(plain) = state
            .plain
            .clone()
            .filter(|pl| !pl.files.is_empty() && !self.worktrees.is_persons(Path::new(&pl.path)))
        {
            state.dirty.push(plain);
        }
        state.dirty.append(&mut state.saved);
        if !dry {
            Worktrees::refuse_dirty(&state, p.force == Some(true))?;
        }
        // Only --delete-branches removes branches, merged too: they are the person's (12/19).
        let all_branches = p.delete_branches == Some(true);
        let branches = if all_branches {
            [state.merged.as_slice(), &state.unmerged].concat()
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
        if !dry && !all_branches {
            self.worktrees.keep_subtree_commits(&state).await?;
        }
        let r = self
            .store
            .command(call, |c, ctx| c.task_delete(ctx, &core_p))
            .map_err(live_runs_hint)?;
        let runs_dir = &self.rt.config.runs_dir;
        let bytes_freed = cleanup::bytes_of(&r.log_paths, runs_dir);
        if !dry {
            if let Some(s) = &still_ships {
                self.worktrees.note_still_ships(&title, "deleted", s);
            }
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
            // Their refs hold what the person was just told would go.
            for (repo, task) in &state.saved_refs {
                self.worktrees.drop_saved(Path::new(repo), task).await;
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
            still_ships,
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
        if open
            .items
            .iter()
            .any(|a| a.is_card(AskReason::OrphanFiles, ORPHAN_ASK))
        {
            return Ok(());
        }
        let mut shown: Vec<String> = all.iter().take(20).map(|p| format!("- {p}")).collect();
        if all.len() > 20 {
            shown.push(format!("- … and {} more", all.len() - 20));
        }
        let p = CreateAskParams {
            reason: Some(AskReason::OrphanFiles),
            options: Vec::new(),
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

    /// The person's answer to a repo ask is applied however it was given (UI, TUI, CLI).
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| me.on_committed(b));
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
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
        reg.sync("task.tree", move |p: tree::TreeParams, _: &Call| {
            let full = me.store.query(|c| c.task_tree(&p.tree))?;
            Ok(tree::shorten(full, p.max_text))
        })?;
        async_method!(reg, self, "task.update", |me, p: UpdateParams, call| me
            .update(p, &call)
            .await);
        Self::register_moves(&self, reg)?;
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
        async_method!(reg, self, "task.unarchive", |me, p: IdOnly, call| me
            .unarchive(p.id, &call)
            .await);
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
        sync_cmd!(reg, self, "plan.setParts", SetPartsParams, plan_set_parts);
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
        reg.sync(
            "comment.list",
            move |mut p: CommentListParams, call: &Call| {
                // #658: a leader ran `capi comment list` bare and got exit 7; an agent means its tree.
                if p.root_id.is_none() && p.task_id.is_none() {
                    p.root_id = call.caller.run.as_ref().and_then(|r| r.task_id.clone());
                }
                Ok(json!({ "threads": me.store.query(|c| c.comment_list(&p))? }))
            },
        )?;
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

mod archive;
pub(crate) mod decided;
pub mod inherit;
pub mod input;
mod moves;
mod new_tree;
mod repo_outside;
mod reworded;
mod title_length;
mod tree;

#[cfg(test)]
mod tests;
