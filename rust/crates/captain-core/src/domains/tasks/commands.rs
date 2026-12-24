mod checks;
mod delete;
mod plan;
mod seen;
mod types;

use checks::{
    TreeRepo, check_pr_per_subtask, live_runs_in, refuse_bad_option, refuse_live_runs,
    refuse_new_deadlock, refuse_repo_change, root_of, same_repo, tree_repo,
};

pub use types::{
    AddDepParams, AddDepResult, ApproveParams, ApproveResult, ArchiveResult, DeleteParams,
    DeleteResult, DeleteRoot, IdParams, LogParams, LogResult, MoveParams, PickResult, PlanSeen,
    RemoveDepResult, SeenTask, SetLeaderParams, TaskCreateParams, TaskPatch, TaskResult,
    UnarchiveResult, UpdateParams, UpdateResult,
};

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde_json::json;

use super::rows::{
    all_deps, all_tasks, children_of, find_task, insert_task, load_task, subtree_ids, write_task,
};
use crate::domains::asks::{TASK_ARCHIVED, dismiss_open_asks};
use crate::error::{ErrorExt, OrInternal, conflict, validation};
use crate::model::{Task, TaskDep, TaskIntent, TaskPhase};
use crate::sql::{diff, execute, object, resolve_id, scalar, to_obj};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

fn resolve_task(conn: &Connection, r: &str) -> Result<Task> {
    load_task(conn, &resolve_id(conn, IdKind::Task, r)?)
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

/// Whether a draft is done that a worker worked on. A draft holds nothing above it open, so one that
/// the person started by hand can end under a task that is done already. Its work was merged into
/// that task's branch and stayed there: no check, no push, and a PR without it (exploratory C24,
/// 12/23). One ticked off without a worker has no work to bring.
fn finished_draft(conn: &Connection, before: &Task, after: &Task) -> Result<bool> {
    if after.phase != TaskPhase::Draft
        || after.intent != TaskIntent::Done
        || before.intent == TaskIntent::Done
    {
        return Ok(false);
    }
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM runs WHERE task_id = ?1 AND role = 'worker')",
        [&after.id],
        |r| r.get(0),
    )
    .or_internal()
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
            if before.intent == TaskIntent::Cancelled && after.intent != TaskIntent::Cancelled {
                // Cancelled tasks wait for nothing, so what was linked or moved meanwhile passed.
                let mut tasks = all_tasks(tx.conn)?;
                for t in tasks.iter_mut().filter(|t| t.id == after.id) {
                    t.clone_from(&after);
                }
                refuse_new_deadlock(tx.conn, &tasks, &all_deps(tx.conn)?, "reopening this")?;
            }
            // Above it first: a subtask done after that is what the scheduler checks the tree for.
            if finished_draft(tx.conn, &before, &after)? {
                reopen_ancestors(tx, &after)?;
            }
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
            // An archived one is no work yet: bringing it back reopens what is above.
            if after.archived_at.is_none() {
                reopen_above(tx, std::slice::from_ref(&after.id))?;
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
            let asks_dismissed = dismiss_open_asks(tx, &ids, TASK_ARCHIVED)?;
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
            let ids = subtree_ids(conn, &root.id)?;
            let mut tasks = all_tasks(conn)?;
            for t in tasks.iter_mut().filter(|t| ids.contains(&t.id)) {
                t.archived_at = None;
            }
            // Archived tasks wait for nothing, so what was linked to them meanwhile passed.
            refuse_new_deadlock(conn, &tasks, &all_deps(conn)?, "restoring this")?;
            let mut restored = Vec::new();
            for id in ids {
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
                // Inside it all is as it was: a tree the person marked done with open subtasks went to
                // work by itself when it was only taken out again (exploratory test 12/23).
                reopen_above(tx, std::slice::from_ref(&root.id))?;
            }
            Ok(UnarchiveResult { restored })
        })
    }
}
