use std::collections::{HashMap, HashSet};

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::derive::deadlocked;
use super::rows::{
    all_deps, all_tasks, children_of, find_task, insert_task, load_task, subtree_ids, write_task,
};
use crate::domains::asks::dismiss_open_asks;
use crate::domains::cleanup::{CleanupItem, CleanupItemKind, CleanupJob, CleanupState, insert_job};
use crate::domains::runs::{runs_of_tasks, select_runs, write_run_obj};
use crate::domains::trials::retire_trials;
use crate::domains::worktrees::worktrees_of;
use crate::error::{ErrorExt, OrInternal, conflict, forbidden, validation};
use crate::json;
use crate::model::{Size, Task, TaskDep, TaskIntent, TaskPhase};
use crate::sql::{diff, execute, object, pluck_strings, query, resolve_id, scalar, to_obj};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

fn resolve_task(conn: &Connection, r: &str) -> Result<Task> {
    load_task(conn, &resolve_id(conn, IdKind::Task, r)?)
}

/// Where a task's tree works: its top-level task's repo (§15.1), the workspace, or no repository
/// at all (§15.2).
#[derive(Debug, Clone, PartialEq, Eq)]
enum TreeRepo {
    NoRepo,
    Workspace,
    Repo(String),
}

fn root_of(conn: &Connection, task: &Task) -> Result<Task> {
    let mut at = task.clone();
    while let Some(p) = at.parent_id.clone() {
        at = load_task(conn, &p)?;
    }
    Ok(at)
}

fn tree_repo(conn: &Connection, task: &Task) -> Result<TreeRepo> {
    let root = root_of(conn, task)?;
    Ok(if root.no_repo {
        TreeRepo::NoRepo
    } else {
        root.repo.map_or(TreeRepo::Workspace, TreeRepo::Repo)
    })
}

fn same_repo(a: &str, b: &str) -> bool {
    let norm = |r: &str| {
        r.strip_prefix("./")
            .unwrap_or(r)
            .trim_end_matches('/')
            .to_owned()
    };
    norm(a) == norm(b)
}

/// A tree's repository is fixed once any of it has a worktree: branches live in that repository.
fn refuse_repo_change(conn: &Connection, task: &Task, what: &str) -> Result<()> {
    if worktrees_of(conn, &subtree_ids(conn, &task.id)?)?.is_empty() {
        return Ok(());
    }
    Err(conflict(format!(
        "{what}: {}'s tree already has worktrees in its repository",
        task.id
    ))
    .hint("make a new task in the other repository instead"))
}

/// One PR per subtask is a choice about a whole tree in a repository, made before its branches are
/// cut: where a subtask's branch starts depends on it. The top-level task's own worktree does not
/// count, since the leader that writes the plan already runs there.
fn check_pr_per_subtask(conn: &Connection, before: Option<&Task>, after: &Task) -> Result<()> {
    if before.and_then(|b| b.pr_per_subtask) != after.pr_per_subtask {
        if after.parent_id.is_some() {
            return Err(validation(
                "PRs are chosen for the whole tree; set prPerSubtask on the top-level task",
            ));
        }
        if let Some(b) = before {
            let below: Vec<String> = subtree_ids(conn, &b.id)?.into_iter().skip(1).collect();
            if !worktrees_of(conn, &below)?.is_empty() {
                return Err(conflict(format!(
                    "prPerSubtask cannot change: subtasks of {} already have branches",
                    b.id
                )));
            }
        }
    }
    if after.no_repo && after.pr_per_subtask == Some(true) {
        return Err(validation(
            "a task without a repository has no PRs: leave prPerSubtask off",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateParams {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<TaskPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_per_subtask: Option<bool>,
    /// A plan option (#108).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskResult {
    pub task: Task,
}

/// Fields a caller may change with `task.update`. `Some(None)` sets a nullable field to null.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<TaskIntent>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub effort: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub size: Option<Option<Size>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub repo: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_per_subtask: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateParams {
    pub id: String,
    pub expect_version: i64,
    pub patch: TaskPatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub task: Task,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveParams {
    pub id: String,
    pub expect_version: i64,
    pub new_parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetLeaderParams {
    pub id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddDepParams {
    pub blocker_id: String,
    pub blocked_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddDepResult {
    pub dep: TaskDep,
    pub added: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveDepResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogParams {
    pub id: String,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdParams {
    pub id: String,
    /// Protocol fields the core does not use (`stopRuns`, `force`: the daemon acts on them). Kept
    /// so the idempotency hash covers the request as sent, as in TS.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl IdParams {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveResult {
    pub archived: Vec<String>,
    pub asks_dismissed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnarchiveResult {
    pub restored: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveParams {
    pub id: String,
    pub expect_version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApproveResult {
    pub approved: Vec<String>,
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickResult {
    pub parent_id: String,
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branches: Option<Vec<String>>,
    /// Protocol fields the core does not use (`force`); see [`IdParams::extra`].
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteRoot {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResult {
    pub root: DeleteRoot,
    pub tasks: i64,
    pub runs: i64,
    pub asks: i64,
    pub events_purged: i64,
    /// Run log files to remove; the daemon also derives keyframe dirs from them.
    pub log_paths: Vec<String>,
    /// Worktree directories still on disk; the cleanup job removes them (§5.9).
    pub worktrees: Vec<String>,
    pub cleanup_job_id: Option<String>,
}

fn count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn cas_load(conn: &Connection, r: &str, expect_version: i64) -> Result<Task> {
    let task = resolve_task(conn, r)?;
    if task.version != expect_version {
        return Err(conflict(format!(
            "task {} is at version {}, not {expect_version}",
            task.id, task.version
        ))
        .hint("re-read the task and apply your change to the current value")
        .data(json!({ "current": task })));
    }
    Ok(task)
}

pub(crate) fn write_change(tx: &mut Tx<'_>, kind: &str, before: &Task, after: &Task) -> Result<()> {
    let Some((b, a)) = diff(&to_obj(before)?, &to_obj(after)?) else {
        return Ok(());
    };
    write_task(tx.conn, &before.id, &a)?;
    tx.emit(
        kind,
        "task",
        &before.id,
        object(json!({ "before": b, "after": a })),
    )?;
    Ok(())
}

/// Still to be worked on: not done or cancelled.
const fn is_open(i: TaskIntent) -> bool {
    !matches!(i, TaskIntent::Done | TaskIntent::Cancelled)
}

/// A done task can't hold open work (#254: a subtask reopened under a done tree sat ⚪ forever, the
/// root stayed ✅ and nothing scheduled it). Reopening or adding work under it reopens each done
/// ancestor, so its leader and the scheduler pick the tree up again. So does one being verified: its
/// check is of work that is not all there yet, and passing would land the tree without the new
/// subtask (exploratory X1, 12/22). Cancelled ones stay: someone decided against that work.
fn reopen_ancestors(tx: &mut Tx<'_>, task: &Task) -> Result<()> {
    let mut at = task.parent_id.clone();
    while let Some(id) = at.take() {
        let before = load_task(tx.conn, &id)?;
        at.clone_from(&before.parent_id);
        if !matches!(before.intent, TaskIntent::Done | TaskIntent::Verify) {
            continue;
        }
        let after = Task {
            intent: TaskIntent::Todo,
            version: before.version + 1,
            updated_at: tx.now().to_owned(),
            ..before.clone()
        };
        write_change(tx, "task.updated", &before, &after)?;
    }
    Ok(())
}

/// Work that just became live (approved, or back from the archive) reopens what is above it.
fn reopen_above(tx: &mut Tx<'_>, ids: &[String]) -> Result<()> {
    for id in ids {
        let task = load_task(tx.conn, id)?;
        if is_open(task.intent) && task.phase == TaskPhase::Approved {
            reopen_ancestors(tx, &task)?;
        }
    }
    Ok(())
}

/// Sibling order is a REAL so an insert touches one row. Halving can run out of precision after
/// ~50 inserts at the same spot; renumbering would rewrite siblings, so it waits until that
/// happens.
fn ord_for(
    conn: &Connection,
    parent_id: Option<&str>,
    before: Option<&str>,
    this: Option<&str>,
) -> Result<f64> {
    let siblings: Vec<Task> = children_of(conn, parent_id)?
        .into_iter()
        .filter(|t| Some(t.id.as_str()) != this)
        .collect();
    let Some(before_ref) = before else {
        return Ok(siblings.last().map_or(0.0, |t| t.ord) + 1.0);
    };
    let before_id = resolve_id(conn, IdKind::Task, before_ref)?;
    let i = siblings
        .iter()
        .position(|t| t.id == before_id)
        .ok_or_else(|| {
            validation(format!(
                "{before_ref} is not a sibling at the target position"
            ))
        })?;
    let next = siblings[i].ord;
    Ok(match i.checked_sub(1).map(|j| siblings[j].ord) {
        None => next - 1.0,
        Some(prev) => f64::midpoint(prev, next),
    })
}

fn live_runs_in(conn: &Connection, task_ids: &[String]) -> Result<Vec<String>> {
    Ok(runs_of_tasks(conn, task_ids)?
        .into_iter()
        .filter(|r| !r.run.state.is_terminal())
        .map(|r| r.run.id)
        .collect())
}

fn refuse_live_runs(live: &[String]) -> Result<()> {
    if live.is_empty() {
        return Ok(());
    }
    Err(forbidden(format!(
        "{} run(s) in this subtree are still active",
        live.len()
    ))
    .hint("stop them first (--stop-runs)")
    .data(json!({ "runs": live })))
}

/// Dependency cycles are caught by addDep, but a dependency can also deadlock with tree edges: a
/// parent finishes only after its children, so "P blocks X" plus "X blocks a child of P" can
/// never run.
fn refuse_new_deadlock(
    conn: &Connection,
    tasks: &[Task],
    deps: &[TaskDep],
    what: &str,
) -> Result<()> {
    let before: HashSet<String> = deadlocked(&all_tasks(conn)?, &all_deps(conn)?)
        .into_iter()
        .collect();
    let added: Vec<String> = deadlocked(tasks, deps)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect();
    if added.is_empty() {
        return Ok(());
    }
    Err(validation(format!(
        "{what} would deadlock with the task tree: {} could never start",
        added.join(", ")
    ))
    .hint("a parent finishes only after all its children, so a child cannot wait on what waits on its parent")
    .data(json!({ "deadlocked": added })))
}

/// Options are alternatives inside a plan: only under a draft task, never under another option.
fn refuse_bad_option(parent: Option<&Task>, phase: Option<TaskPhase>) -> Result<()> {
    let Some(parent) = parent else {
        return Err(validation(
            "a plan option needs a parent: the task it splits",
        ));
    };
    if parent.phase != TaskPhase::Draft {
        return Err(validation(format!(
            "{} is not a draft: options are offered only while its plan is open",
            parent.id
        )));
    }
    if parent.is_option {
        return Err(validation(format!(
            "{} is itself an option: put subtasks under it, not options",
            parent.id
        )));
    }
    if phase == Some(TaskPhase::Approved) {
        return Err(validation("a plan option is always a draft"));
    }
    Ok(())
}

/// Archive every not-yet-archived task of `ids`, returning those it archived.
fn archive_ids(tx: &Tx<'_>, ids: &[String]) -> Result<Vec<String>> {
    let mut archived = Vec::new();
    for id in ids {
        let t = load_task(tx.conn, id)?;
        if t.archived_at.is_some() {
            continue;
        }
        write_task(
            tx.conn,
            id,
            &object(json!({
                "archivedAt": tx.now(),
                "version": t.version + 1,
                "updatedAt": tx.now(),
            })),
        )?;
        archived.push(id.clone());
    }
    Ok(archived)
}

fn remove_dep_row(tx: &mut Tx<'_>, dep: &TaskDep) -> Result<()> {
    execute(
        tx.conn,
        "DELETE FROM task_deps WHERE blocker_id = ?1 AND blocked_id = ?2",
        &[&dep.blocker_id, &dep.blocked_id],
    )?;
    tx.emit(
        "task.deps_changed",
        "task",
        &dep.blocked_id,
        object(json!({ "removed": dep })),
    )?;
    Ok(())
}

impl Core {
    pub fn task_create(
        &mut self,
        ctx: &Ctx,
        p: &TaskCreateParams,
    ) -> Result<CommandOutput<TaskResult>> {
        self.command("task.create", ctx, p, |tx| {
            let conn = tx.conn;
            let parent = p
                .parent_id
                .as_deref()
                .map(|r| resolve_task(conn, r))
                .transpose()?;
            if let Some(parent) = &parent {
                if parent.archived_at.is_some() {
                    return Err(conflict(format!("parent {} is archived", parent.id))
                        .hint("unarchive it first"));
                }
                // A subtask works where its tree does. Repeating the tree's own choice is
                // harmless (Captain passed --no-repo / the tree's --repo to subtasks, 12/17).
                if p.repo.is_some() || p.no_repo.is_some() {
                    let tree = tree_repo(conn, parent)?;
                    let same = match &p.repo {
                        None => (p.no_repo == Some(true)) == (tree == TreeRepo::NoRepo),
                        Some(r) => {
                            p.no_repo != Some(true)
                                && matches!(&tree, TreeRepo::Repo(t) if same_repo(r, t))
                        }
                    };
                    if !same {
                        let place = match &tree {
                            TreeRepo::NoRepo => "in no repository".to_owned(),
                            TreeRepo::Repo(r) => format!("in {r}"),
                            TreeRepo::Workspace => "in the workspace".to_owned(),
                        };
                        return Err(validation(format!(
                            "a subtask works where its tree does ({place}); leave --repo and --no-repo off subtasks: the top-level task sets them"
                        ))
                        .hint(format!(
                            "run the same command without them (the tree's top-level task: capi task get {})",
                            root_of(conn, parent)?.id
                        )));
                    }
                }
            }
            let is_option = p.option == Some(true);
            if is_option {
                refuse_bad_option(parent.as_ref(), p.phase)?;
            }
            if p.repo.is_some() && p.no_repo == Some(true) {
                return Err(validation("a task has a repo or noRepo, not both"));
            }
            let parent_id = parent.as_ref().map(|t| t.id.clone());
            let phase = if is_option {
                TaskPhase::Draft
            } else {
                p.phase
                    .or(parent.as_ref().map(|t| t.phase))
                    .unwrap_or(TaskPhase::Approved)
            };
            let task = Task {
                id: tx.new_id(IdKind::Task)?,
                ord: ord_for(conn, parent_id.as_deref(), p.before.as_deref(), None)?,
                parent_id,
                title: p.title.clone(),
                brief: p.brief.clone().unwrap_or_default(),
                acceptance: p.acceptance.clone().unwrap_or_default(),
                phase,
                intent: TaskIntent::Todo,
                archived_at: None,
                model: p.model.clone(),
                effort: p.effort.clone(),
                size: p.size,
                leader_run_id: None,
                picked_run_id: None,
                repo: if parent.is_none() { p.repo.clone() } else { None },
                is_option,
                no_repo: parent.is_none() && p.no_repo == Some(true),
                pr_per_subtask: p.pr_per_subtask,
                version: 0,
                created_at: tx.now().to_owned(),
                updated_at: tx.now().to_owned(),
            };
            check_pr_per_subtask(conn, None, &task)?;
            insert_task(conn, &task)?;
            tx.emit(
                "task.created",
                "task",
                &task.id,
                object(json!({ "task": task })),
            )?;
            if task.phase == TaskPhase::Approved {
                reopen_ancestors(tx, &task)?;
            }
            Ok(TaskResult { task })
        })
    }

    pub fn task_update(
        &mut self,
        ctx: &Ctx,
        p: &UpdateParams,
    ) -> Result<CommandOutput<UpdateResult>> {
        self.command("task.update", ctx, p, |tx| {
            let before = cas_load(tx.conn, &p.id, p.expect_version)?;
            let patch = &p.patch;
            if matches!(patch.repo, Some(Some(_))) && patch.no_repo == Some(true) {
                return Err(validation("a task has a repo or noRepo, not both"));
            }
            let mut merged = before.clone();
            if let Some(v) = &patch.title {
                merged.title.clone_from(v);
            }
            if let Some(v) = &patch.brief {
                merged.brief.clone_from(v);
            }
            if let Some(v) = &patch.acceptance {
                merged.acceptance.clone_from(v);
            }
            if let Some(v) = patch.intent {
                merged.intent = v;
            }
            if let Some(v) = &patch.model {
                merged.model.clone_from(v);
            }
            if let Some(v) = &patch.effort {
                merged.effort.clone_from(v);
            }
            if let Some(v) = patch.size {
                merged.size = v;
            }
            if let Some(v) = &patch.repo {
                merged.repo.clone_from(v);
            }
            if let Some(v) = patch.no_repo {
                merged.no_repo = v;
            }
            if let Some(v) = patch.pr_per_subtask {
                merged.pr_per_subtask = Some(v);
            }
            // The two exclude each other (§15.2): naming one clears the other.
            if matches!(patch.repo, Some(Some(_))) {
                merged.no_repo = false;
            }
            if patch.no_repo == Some(true) {
                merged.repo = None;
            }
            if merged == before {
                return Ok(UpdateResult {
                    task: before,
                    changed: false,
                });
            }
            if merged.repo != before.repo || merged.no_repo != before.no_repo {
                if before.parent_id.is_some() {
                    return Err(validation(
                        "a subtask works in its tree’s repository; set repo on the top-level task",
                    ));
                }
                refuse_repo_change(tx.conn, &before, "repo cannot change")?;
            }
            check_pr_per_subtask(tx.conn, Some(&before), &merged)?;
            let after = Task {
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..merged
            };
            write_change(tx, "task.updated", &before, &after)?;
            if is_open(after.intent) && !is_open(before.intent) {
                reopen_ancestors(tx, &after)?;
            }
            Ok(UpdateResult {
                task: after,
                changed: true,
            })
        })
    }

    pub fn task_move(&mut self, ctx: &Ctx, p: &MoveParams) -> Result<CommandOutput<TaskResult>> {
        self.command("task.move", ctx, p, |tx| {
            let conn = tx.conn;
            let before = cas_load(conn, &p.id, p.expect_version)?;
            let parent = p
                .new_parent_id
                .as_deref()
                .map(|r| resolve_task(conn, r))
                .transpose()?;
            if let Some(parent) = &parent {
                if parent.archived_at.is_some() {
                    return Err(conflict(format!("{} is archived", parent.id)));
                }
                let mut at = Some(parent.clone());
                while let Some(t) = at {
                    if t.id == before.id {
                        return Err(validation(
                            "a task cannot move under itself or its descendant",
                        ));
                    }
                    at = match &t.parent_id {
                        Some(pid) => find_task(conn, pid)?,
                        None => None,
                    };
                }
            }
            // The moved subtree keeps working where it did, or must not have started anywhere.
            let from_repo = tree_repo(conn, &before)?;
            let to_repo = match &parent {
                None => from_repo.clone(),
                Some(p) => tree_repo(conn, p)?,
            };
            if to_repo != from_repo {
                refuse_repo_change(conn, &before, "this move changes its repository")?;
            }
            let parent_id = parent.as_ref().map(|t| t.id.clone());
            let after = Task {
                repo: match (&parent, &from_repo) {
                    (None, TreeRepo::Repo(r)) => Some(r.clone()),
                    _ => None,
                },
                no_repo: parent.is_none() && from_repo == TreeRepo::NoRepo,
                // Under another task, that tree's own choice holds.
                pr_per_subtask: before.pr_per_subtask.map(|v| v && parent.is_none()),
                ord: ord_for(
                    conn,
                    parent_id.as_deref(),
                    p.before.as_deref(),
                    Some(&before.id),
                )?,
                parent_id,
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            let tasks: Vec<Task> = all_tasks(conn)?
                .into_iter()
                .map(|t| if t.id == after.id { after.clone() } else { t })
                .collect();
            refuse_new_deadlock(conn, &tasks, &all_deps(conn)?, "this move")?;
            write_change(tx, "task.moved", &before, &after)?;
            if is_open(after.intent) && after.phase == TaskPhase::Approved {
                reopen_ancestors(tx, &after)?;
            }
            Ok(TaskResult { task: after })
        })
    }

    /// Record a task's leader run (§11). Daemon-internal, not a protocol method.
    pub fn task_set_leader(
        &mut self,
        ctx: &Ctx,
        p: &SetLeaderParams,
    ) -> Result<CommandOutput<TaskResult>> {
        self.command("task.setLeader", ctx, p, |tx| {
            let before = resolve_task(tx.conn, &p.id)?;
            let after = Task {
                leader_run_id: Some(p.run_id.clone()),
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            write_change(tx, "task.updated", &before, &after)?;
            Ok(TaskResult { task: after })
        })
    }

    pub fn task_add_dep(
        &mut self,
        ctx: &Ctx,
        p: &AddDepParams,
    ) -> Result<CommandOutput<AddDepResult>> {
        self.command("task.addDep", ctx, p, |tx| {
            let conn = tx.conn;
            let dep = TaskDep {
                blocker_id: resolve_id(conn, IdKind::Task, &p.blocker_id)?,
                blocked_id: resolve_id(conn, IdKind::Task, &p.blocked_id)?,
            };
            if dep.blocker_id == dep.blocked_id {
                return Err(validation("a task cannot block itself"));
            }
            let exists = scalar(
                conn,
                "SELECT 1 FROM task_deps WHERE blocker_id = ?1 AND blocked_id = ?2",
                &[&dep.blocker_id, &dep.blocked_id],
            )?;
            if !exists.is_null() {
                return Ok(AddDepResult { dep, added: false });
            }
            // A cycle exists if the blocker is already (transitively) blocked by the blocked task.
            let cycle = scalar(
                conn,
                "WITH RECURSIVE down(id) AS (
                   SELECT blocked_id FROM task_deps WHERE blocker_id = ?1
                   UNION SELECT d.blocked_id FROM task_deps d JOIN down ON d.blocker_id = down.id
                 ) SELECT 1 FROM down WHERE id = ?2",
                &[&dep.blocked_id, &dep.blocker_id],
            )?;
            if !cycle.is_null() {
                return Err(validation("this dependency would create a cycle")
                    .data(serde_json::to_value(&dep).or_internal()?));
            }
            let mut deps = all_deps(conn)?;
            deps.push(dep.clone());
            refuse_new_deadlock(conn, &all_tasks(conn)?, &deps, "this dependency")?;
            execute(
                conn,
                "INSERT INTO task_deps (blocker_id, blocked_id) VALUES (?1, ?2)",
                &[&dep.blocker_id, &dep.blocked_id],
            )?;
            tx.emit(
                "task.deps_changed",
                "task",
                &dep.blocked_id,
                object(json!({ "added": dep })),
            )?;
            Ok(AddDepResult { dep, added: true })
        })
    }

    pub fn task_remove_dep(
        &mut self,
        ctx: &Ctx,
        p: &AddDepParams,
    ) -> Result<CommandOutput<RemoveDepResult>> {
        self.command("task.removeDep", ctx, p, |tx| {
            let conn = tx.conn;
            let dep = TaskDep {
                blocker_id: resolve_id(conn, IdKind::Task, &p.blocker_id)?,
                blocked_id: resolve_id(conn, IdKind::Task, &p.blocked_id)?,
            };
            let n = execute(
                conn,
                "DELETE FROM task_deps WHERE blocker_id = ?1 AND blocked_id = ?2",
                &[&dep.blocker_id, &dep.blocked_id],
            )?;
            if n == 0 {
                return Ok(RemoveDepResult { removed: false });
            }
            tx.emit(
                "task.deps_changed",
                "task",
                &dep.blocked_id,
                object(json!({ "removed": dep })),
            )?;
            Ok(RemoveDepResult { removed: true })
        })
    }

    /// Notes and evidence live only in the event log: they are history, not state.
    pub fn task_log(&mut self, ctx: &Ctx, p: &LogParams) -> Result<CommandOutput<LogResult>> {
        self.command("task.log", ctx, p, |tx| {
            let task = resolve_task(tx.conn, &p.id)?;
            let seq = tx.emit(
                "task.logged",
                "task",
                &task.id,
                object(json!({ "kind": p.kind, "text": p.text })),
            )?;
            Ok(LogResult { seq })
        })
    }

    /// The database half of `task.archive` (§5.9). Worktree removal is the daemon's, after this
    /// commits. Refuses while any run in the subtree holds (or waits for) a process.
    pub fn task_archive(
        &mut self,
        ctx: &Ctx,
        p: &IdParams,
    ) -> Result<CommandOutput<ArchiveResult>> {
        self.command("task.archive", ctx, p, |tx| {
            let root = resolve_task(tx.conn, &p.id)?;
            let ids = subtree_ids(tx.conn, &root.id)?;
            refuse_live_runs(&live_runs_in(tx.conn, &ids)?)?;
            let archived = archive_ids(tx, &ids)?;
            let asks_dismissed = dismiss_open_asks(tx, &ids, "task archived")?;
            if !archived.is_empty() {
                let now = tx.now().to_owned();
                tx.emit(
                    "task.archived",
                    "task",
                    &root.id,
                    object(json!({ "ids": archived, "archivedAt": now })),
                )?;
            }
            Ok(ArchiveResult {
                archived,
                asks_dismissed,
            })
        })
    }

    pub fn task_unarchive(
        &mut self,
        ctx: &Ctx,
        p: &IdParams,
    ) -> Result<CommandOutput<UnarchiveResult>> {
        self.command("task.unarchive", ctx, p, |tx| {
            let conn = tx.conn;
            let root = resolve_task(conn, &p.id)?;
            if let Some(pid) = &root.parent_id {
                let parent = load_task(conn, pid)?;
                if parent.archived_at.is_some() {
                    return Err(conflict(format!("parent {} is archived", parent.id))
                        .hint("unarchive it instead"));
                }
            }
            let mut restored = Vec::new();
            for id in subtree_ids(conn, &root.id)? {
                let t = load_task(conn, &id)?;
                if t.archived_at.is_none() {
                    continue;
                }
                write_task(
                    conn,
                    &id,
                    &object(json!({
                        "archivedAt": null,
                        "version": t.version + 1,
                        "updatedAt": tx.now(),
                    })),
                )?;
                restored.push(id);
            }
            if !restored.is_empty() {
                tx.emit(
                    "task.unarchived",
                    "task",
                    &root.id,
                    object(json!({ "ids": restored })),
                )?;
                reopen_above(tx, &restored)?;
            }
            Ok(UnarchiveResult { restored })
        })
    }

    /// Approve a plan (§5.2, §12): validate the draft part of the subtree and turn it approved in
    /// one transaction. Only drafts change; approved tasks in the subtree are left as they are.
    #[allow(clippy::too_many_lines)]
    pub fn plan_approve(
        &mut self,
        ctx: &Ctx,
        p: &ApproveParams,
    ) -> Result<CommandOutput<ApproveResult>> {
        self.command("plan.approve", ctx, p, |tx| {
            let conn = tx.conn;
            let root = cas_load(conn, &p.id, p.expect_version)?;
            let tasks = all_tasks(conn)?;
            let by_id: HashMap<&str, &Task> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
            let in_subtree: HashSet<String> = subtree_ids(conn, &root.id)?.into_iter().collect();
            let live = |t: &Task| t.archived_at.is_none() && t.intent != TaskIntent::Cancelled;
            let drafts: Vec<&Task> = tasks
                .iter()
                .filter(|t| in_subtree.contains(&t.id) && t.phase == TaskPhase::Draft && live(t))
                .collect();
            if drafts.is_empty() {
                return Ok(ApproveResult {
                    approved: Vec::new(),
                    task: root,
                });
            }

            let mut problems: Vec<serde_json::Value> = Vec::new();
            let mut problem = |task_id: &str, kind: &str, message: String| {
                problems.push(json!({ "taskId": task_id, "problem": kind, "message": message }));
            };
            if let Some(parent) = root.parent_id.as_deref().and_then(|p| by_id.get(p))
                && parent.phase == TaskPhase::Draft {
                    problem(
                        &root.id,
                        "parent_is_draft",
                        format!(
                            "its parent {} is still a draft: approve the parent's plan",
                            parent.id
                        ),
                    );
                }
            let has_kids: HashSet<Option<&str>> = tasks
                .iter()
                .filter(|t| live(t))
                .map(|t| t.parent_id.as_deref())
                .collect();
            for t in &drafts {
                if has_kids.contains(&Some(t.id.as_str())) {
                    continue;
                }
                if t.brief.trim().is_empty() {
                    problem(&t.id, "no_brief", format!("\"{}\" has no brief", t.title));
                }
                if t.acceptance.trim().is_empty() {
                    problem(
                        &t.id,
                        "no_acceptance",
                        format!("\"{}\" has no acceptance criteria", t.title),
                    );
                }
            }
            let mut option_parents: Vec<&str> = Vec::new();
            for t in &tasks {
                if in_subtree.contains(&t.id) && t.is_option && live(t)
                    && let Some(pid) = t.parent_id.as_deref()
                        && !option_parents.contains(&pid) {
                            option_parents.push(pid);
                        }
            }
            for id in option_parents {
                if let Some(t) = by_id.get(id) {
                    problem(
                        &t.id,
                        "unpicked_options",
                        format!(
                            "\"{}\" still has plan options to choose from: pick one (capi plan pick)",
                            t.title
                        ),
                    );
                }
            }
            let stuck: HashSet<String> = deadlocked(&tasks, &all_deps(conn)?).into_iter().collect();
            for t in &drafts {
                if stuck.contains(&t.id) {
                    problem(
                        &t.id,
                        "deadlock",
                        format!(
                            "\"{}\" waits on a cycle of dependencies and could never start",
                            t.title
                        ),
                    );
                }
            }
            if !problems.is_empty() {
                let messages: Vec<&str> = problems
                    .iter()
                    .filter_map(|x| x.get("message").and_then(serde_json::Value::as_str))
                    .collect();
                let unpicked = problems
                    .iter()
                    .any(|x| x.get("problem").and_then(serde_json::Value::as_str) == Some("unpicked_options"));
                return Err(validation(format!(
                    "the plan has {} problem(s): {}",
                    problems.len(),
                    messages.join("; ")
                ))
                .hint(if unpicked {
                    "pick one option first (capi plan pick <option> --expect-version <v>), then approve again"
                } else {
                    "fix them (capi task set / task unblock) and approve again"
                })
                .data(json!({ "problems": problems })));
            }

            let drafts: Vec<Task> = drafts.into_iter().cloned().collect();
            let mut approved = Vec::new();
            for t in drafts {
                let after = Task {
                    phase: TaskPhase::Approved,
                    version: t.version + 1,
                    updated_at: tx.now().to_owned(),
                    ..t.clone()
                };
                write_change(tx, "task.updated", &t, &after)?;
                approved.push(t.id.clone());
            }
            reopen_above(tx, &approved)?;
            let task = load_task(tx.conn, &root.id)?;
            Ok(ApproveResult { approved, task })
        })
    }

    /// Pick one plan option (#108): its subtasks move up under the planned task, in place of the
    /// options; every option (the picked one, now empty, included) is archived with its subtree,
    /// so the ones not picked stay readable and can be unarchived. Dependencies between a kept
    /// task and an archived one are removed.
    pub fn plan_pick(&mut self, ctx: &Ctx, p: &ApproveParams) -> Result<CommandOutput<PickResult>> {
        self.command("plan.pick", ctx, p, |tx| {
            let conn = tx.conn;
            let option = cas_load(conn, &p.id, p.expect_version)?;
            let Some(parent_id) = option.parent_id.clone().filter(|_| option.is_option) else {
                return Err(validation(format!("{} is not a plan option", option.id)));
            };
            if option.archived_at.is_some() || option.intent == TaskIntent::Cancelled {
                return Err(conflict(format!(
                    "option {} is archived or cancelled",
                    option.id
                )));
            }
            let options: Vec<Task> = children_of(conn, Some(&parent_id))?
                .into_iter()
                .filter(|t| t.is_option && t.archived_at.is_none())
                .collect();
            let dropped: Vec<String> = options
                .iter()
                .filter(|t| t.id != option.id)
                .map(|t| t.id.clone())
                .collect();

            let mut kept = Vec::new();
            for kid in children_of(conn, Some(&option.id))? {
                if kid.archived_at.is_some() {
                    continue;
                }
                let after = Task {
                    parent_id: Some(parent_id.clone()),
                    // Before the option itself: the kept subtasks take the options' place.
                    ord: ord_for(conn, Some(&parent_id), Some(&option.id), Some(&kid.id))?,
                    version: kid.version + 1,
                    updated_at: tx.now().to_owned(),
                    ..kid.clone()
                };
                write_change(tx, "task.moved", &kid, &after)?;
                kept.push(kid.id.clone());
            }

            let mut gone: HashSet<String> = HashSet::new();
            for o in &options {
                let ids = subtree_ids(conn, &o.id)?;
                let live = live_runs_in(conn, &ids)?;
                if !live.is_empty() {
                    return Err(forbidden(format!("option {} has active runs", o.id))
                        .hint("stop them first")
                        .data(json!({ "runs": live })));
                }
                let archived = archive_ids(tx, &ids)?;
                gone.extend(archived.iter().cloned());
                dismiss_open_asks(tx, &ids, "plan option not picked")?;
                if !archived.is_empty() {
                    let now = tx.now().to_owned();
                    tx.emit(
                        "task.archived",
                        "task",
                        &o.id,
                        object(json!({ "ids": archived, "archivedAt": now })),
                    )?;
                }
            }
            for dep in all_deps(conn)? {
                if gone.contains(&dep.blocker_id) == gone.contains(&dep.blocked_id) {
                    continue;
                }
                remove_dep_row(tx, &dep)?;
            }
            tx.emit(
                "plan.picked",
                "task",
                &parent_id,
                object(json!({
                    "picked": option.id,
                    "title": option.title,
                    "kept": kept,
                    "dropped": dropped,
                })),
            )?;
            Ok(PickResult {
                parent_id,
                kept,
                dropped,
            })
        })
    }

    /// Hard delete of a subtree (§5.9), the one exception to the append-only log. In one
    /// transaction: delete the rows, purge every event about them (so a replay can't resurrect the
    /// tree), append a `task.deleted` tombstone, and record a cleanup job for the files the daemon
    /// removes afterwards.
    ///
    /// References from surviving rows (a run resumed from a deleted run) are cleared with ordinary
    /// update events, so replaying what remains reaches the same state.
    #[allow(clippy::too_many_lines)]
    pub fn task_delete(
        &mut self,
        ctx: &Ctx,
        p: &DeleteParams,
    ) -> Result<CommandOutput<DeleteResult>> {
        self.command("task.delete", ctx, p, |tx| {
            let conn = tx.conn;
            let root = resolve_task(conn, &p.id)?;
            let task_ids = subtree_ids(conn, &root.id)?;
            refuse_live_runs(&live_runs_in(conn, &task_ids)?)?;
            let runs = runs_of_tasks(conn, &task_ids)?;
            let run_ids: Vec<String> = runs.iter().map(|r| r.run.id.clone()).collect();
            let tasks_json = serde_json::to_string(&task_ids).or_internal()?;
            let runs_json = serde_json::to_string(&run_ids).or_internal()?;

            // Surviving runs that were resumed from a run being deleted.
            let outside = select_runs(
                conn,
                "WHERE resumed_from IN (SELECT value FROM json_each(?1))
                   AND (task_id IS NULL OR task_id NOT IN (SELECT value FROM json_each(?2)))",
                &[&runs_json, &tasks_json],
            )?;
            for r in outside {
                write_run_obj(conn, &r.run.id, &object(json!({ "resumedFrom": null })))?;
                tx.emit(
                    "run.updated",
                    "run",
                    &r.run.id,
                    object(json!({
                        "before": { "resumedFrom": r.run.resumed_from },
                        "after": { "resumedFrom": null },
                    })),
                )?;
            }

            let ask_ids = pluck_strings(
                conn,
                "SELECT id FROM asks WHERE task_id IN (SELECT value FROM json_each(?1))
                   OR run_id IN (SELECT value FROM json_each(?2))",
                &[&tasks_json, &runs_json],
            )?;
            let asks_json = serde_json::to_string(&ask_ids).or_internal()?;
            let sub_ids = pluck_strings(
                conn,
                "SELECT id FROM subscriptions WHERE task_id IN (SELECT value FROM json_each(?1))",
                &[&tasks_json],
            )?;
            let subs_json = serde_json::to_string(&sub_ids).or_internal()?;

            // An archive names its whole subtree as of then; a child moved out since survives the
            // delete, so its part of the event is kept (re-keyed to it) instead of purged.
            let deleted: HashSet<&String> = task_ids.iter().collect();
            let shared = query(
                conn,
                "SELECT seq, payload FROM events
                 WHERE type IN ('task.archived', 'task.unarchived') AND entity = 'task'
                   AND entity_id IN (SELECT value FROM json_each(?1))",
                &[&tasks_json],
                |r| Ok((r.get::<_, i64>(0).or_internal()?, r.get::<_, String>(1).or_internal()?)),
            )?;
            for (seq, raw) in shared {
                let Ok(serde_json::Value::Object(mut payload)) = serde_json::from_str(&raw) else {
                    continue;
                };
                let kept: Vec<String> = payload
                    .get("ids")
                    .and_then(serde_json::Value::as_array)
                    .map(|ids| {
                        ids.iter()
                            .filter_map(serde_json::Value::as_str)
                            .filter(|id| !deleted.contains(&(*id).to_owned()))
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                let Some(first) = kept.first().cloned() else {
                    continue;
                };
                payload.insert("ids".into(), json!(kept));
                execute(
                    conn,
                    "UPDATE events SET entity_id = ?1, payload = ?2 WHERE seq = ?3",
                    &[
                        &first,
                        &serde_json::Value::Object(payload).to_string(),
                        &seq,
                    ],
                )?;
            }

            let events_purged = execute(
                conn,
                "DELETE FROM events WHERE
                   (entity = 'task' AND entity_id IN (SELECT value FROM json_each(?1)) AND type NOT LIKE 'comment.%')
                OR (entity = 'run' AND entity_id IN (SELECT value FROM json_each(?2)))
                OR (entity = 'ask' AND entity_id IN (SELECT value FROM json_each(?3)))
                OR (entity = 'subscription' AND entity_id IN (SELECT value FROM json_each(?4)))
                OR (type = 'task.deps_changed' AND (
                      coalesce(json_extract(payload, '$.added.blockerId'), json_extract(payload, '$.removed.blockerId'))
                        IN (SELECT value FROM json_each(?1))
                   OR coalesce(json_extract(payload, '$.added.blockedId'), json_extract(payload, '$.removed.blockedId'))
                        IN (SELECT value FROM json_each(?1))))",
                &[&tasks_json, &runs_json, &asks_json, &subs_json],
            )?;

            let retired_costs = retire_costs(conn, &runs_json, &tasks_json, root.parent_id.as_deref())?;
            let retired_trials = retire_trials(conn, &tasks_json)?;

            execute(conn, "DELETE FROM asks WHERE id IN (SELECT value FROM json_each(?1))", &[&asks_json])?;
            execute(
                conn,
                "DELETE FROM subscriptions WHERE id IN (SELECT value FROM json_each(?1))",
                &[&subs_json],
            )?;
            execute(
                conn,
                "DELETE FROM task_deps WHERE blocker_id IN (SELECT value FROM json_each(?1))
                   OR blocked_id IN (SELECT value FROM json_each(?1))",
                &[&tasks_json],
            )?;
            // Tasks point at their runs (leader, picked) and runs at their tasks: break one side.
            execute(
                conn,
                "UPDATE tasks SET leader_run_id = NULL, picked_run_id = NULL
                 WHERE id IN (SELECT value FROM json_each(?1))",
                &[&tasks_json],
            )?;
            let worktrees: Vec<String> = worktrees_of(conn, &task_ids)?
                .into_iter()
                .filter(|w| w.removed_at.is_none())
                .map(|w| w.path)
                .collect();
            // Comment threads stay (orphaned, §5.5), and so do their events.
            for table in ["worktrees", "verdicts", "plans", "task_commits"] {
                execute(
                    conn,
                    &format!("DELETE FROM {table} WHERE task_id IN (SELECT value FROM json_each(?1))"),
                    &[&tasks_json],
                )?;
            }
            execute(conn, "DELETE FROM runs WHERE id IN (SELECT value FROM json_each(?1))", &[&runs_json])?;
            // After the runs that point at them; trial_results stay as history (§21.5).
            execute(
                conn,
                "DELETE FROM trial_variants WHERE trial_id IN
                   (SELECT id FROM trials WHERE task_id IN (SELECT value FROM json_each(?1)))",
                &[&tasks_json],
            )?;
            execute(conn, "DELETE FROM trials WHERE task_id IN (SELECT value FROM json_each(?1))", &[&tasks_json])?;
            crate::domains::wiki::forget_tasks(conn, &tasks_json)?;
            execute(conn, "DELETE FROM tasks WHERE id IN (SELECT value FROM json_each(?1))", &[&tasks_json])?;

            let log_paths: Vec<String> = runs.iter().map(|r| r.log_path.clone()).collect();
            // Worktrees go before their branches: git refuses to delete a checked-out branch.
            let item = |kind, target: &String| CleanupItem {
                kind,
                target: target.clone(),
                done: false,
                error: None,
            };
            let items: Vec<CleanupItem> = log_paths
                .iter()
                .map(|t| item(CleanupItemKind::File, t))
                .chain(worktrees.iter().map(|t| item(CleanupItemKind::Worktree, t)))
                .chain(
                    p.delete_branches
                        .iter()
                        .flatten()
                        .map(|t| item(CleanupItemKind::Branch, t)),
                )
                .collect();
            let mut cleanup_job_id = None;
            if !items.is_empty() {
                let id = tx.new_id(IdKind::CleanupJob)?;
                insert_job(
                    conn,
                    &CleanupJob {
                        id: id.clone(),
                        created_at: tx.now().to_owned(),
                        items,
                        state: CleanupState::Pending,
                    },
                )?;
                cleanup_job_id = Some(id);
            }
            let result = DeleteResult {
                root: DeleteRoot {
                    id: root.id.clone(),
                    title: root.title.clone(),
                },
                tasks: count(task_ids.len()),
                runs: count(run_ids.len()),
                asks: count(ask_ids.len()),
                events_purged: count(events_purged),
                log_paths,
                worktrees,
                cleanup_job_id,
            };
            let mut tombstone = object(json!({
                "title": root.title,
                "tasks": result.tasks,
                "runs": result.runs,
                "asks": result.asks,
                "eventsPurged": result.events_purged,
            }));
            // Money spent stays spent (#255): the rollups (SESSION_COSTS) read it from here.
            if !retired_costs.is_empty() {
                tombstone.insert("costTaskId".into(), json!(root.parent_id));
                tombstone.insert("retiredCosts".into(), serde_json::Value::Array(retired_costs));
            }
            if !retired_trials.is_empty() {
                tombstone.insert("retiredTrials".into(), serde_json::Value::Array(retired_trials));
            }
            tx.emit("task.deleted", "task", &root.id, tombstone)?;
            Ok(result)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogResult {
    pub seq: i64,
}

/// What the deleted runs spent, per role, for the tombstone (#255): deleting a task does not refund
/// it, so the tree it hung under and the totals keep counting it. Spend retired by earlier deletes
/// under this subtree moves up to the surviving parent (or to no task) with it.
fn retire_costs(
    conn: &Connection,
    runs_json: &str,
    tasks_json: &str,
    parent: Option<&str>,
) -> Result<Vec<serde_json::Value>> {
    execute(
        conn,
        "UPDATE events SET payload = json_set(payload, '$.costTaskId', ?2)
         WHERE type = 'task.deleted' AND json_extract(payload, '$.costTaskId') IN (SELECT value FROM json_each(?1))",
        &[&tasks_json, &parent],
    )?;
    query(
        conn,
        "SELECT role, sum(usd) AS usd, max(est) AS est, count(*) AS n FROM (
           SELECT role, sum(cost_usd) AS usd, max(cost_is_estimate) AS est FROM runs
           WHERE cost_usd IS NOT NULL AND id IN (SELECT value FROM json_each(?1))
           GROUP BY coalesce(session_ref, id)
         ) GROUP BY role ORDER BY role",
        &[&runs_json],
        |r| {
            Ok(json!({
                "role": r.get::<_, String>(0).or_internal()?,
                "usd": r.get::<_, f64>(1).or_internal()?,
                "isEstimate": r.get::<_, Option<i64>>(2).or_internal()? == Some(1),
                "sessions": r.get::<_, i64>(3).or_internal()?,
            }))
        },
    )
}
