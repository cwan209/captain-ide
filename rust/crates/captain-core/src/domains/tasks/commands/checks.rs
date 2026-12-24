//! What refuses a change to a task.

use std::collections::HashSet;

use rusqlite::Connection;
use serde_json::json;

use crate::Result;
use crate::domains::runs::runs_of_tasks;
use crate::domains::tasks::derive::deadlocked;
use crate::domains::tasks::rows::{all_deps, all_tasks, find_task, load_task, subtree_ids};
use crate::domains::worktrees::worktrees_of;
use crate::error::{ErrorExt, conflict, forbidden, validation};
use crate::model::{Task, TaskDep, TaskPhase};

/// Where a task's tree works: its top-level task's repo (§15.1), the workspace, or no repository
/// at all (§15.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TreeRepo {
    NoRepo,
    Workspace,
    Repo(String),
}

pub(super) fn root_of(conn: &Connection, task: &Task) -> Result<Task> {
    let mut at = task.clone();
    while let Some(p) = at.parent_id.clone() {
        at = load_task(conn, &p)?;
    }
    Ok(at)
}

pub(super) fn tree_repo(conn: &Connection, task: &Task) -> Result<TreeRepo> {
    let root = root_of(conn, task)?;
    Ok(if root.no_repo {
        TreeRepo::NoRepo
    } else {
        root.repo.map_or(TreeRepo::Workspace, TreeRepo::Repo)
    })
}

pub(super) fn same_repo(a: &str, b: &str) -> bool {
    let norm = |r: &str| {
        r.strip_prefix("./")
            .unwrap_or(r)
            .trim_end_matches('/')
            .to_owned()
    };
    norm(a) == norm(b)
}

/// A tree's repository is fixed once any of it has a worktree: branches live in that repository.
pub(super) fn refuse_repo_change(conn: &Connection, task: &Task, what: &str) -> Result<()> {
    if worktrees_of(conn, &subtree_ids(conn, &task.id)?)?.is_empty() {
        return Ok(());
    }
    Err(conflict(format!(
        "{what}: {}'s tree already has worktrees in its repository",
        task.id
    ))
    .hint("make a new task in the other repository instead"))
}

/// One PR per subtask is a choice made before branches are cut: where a subtask's branch starts
/// depends on it. It is made for the whole tree, then for each part whose subtasks shall have
/// their own PRs instead of the part. The top-level task's own worktree does not count, since the
/// leader that writes the plan already runs there; a part's does, it was cut as one PR.
pub(super) fn check_pr_per_subtask(
    conn: &Connection,
    before: Option<&Task>,
    after: &Task,
) -> Result<()> {
    if before.and_then(|b| b.pr_per_subtask) != after.pr_per_subtask {
        if let Some(pid) = &after.parent_id
            && after.pr_per_subtask == Some(true)
            && find_task(conn, pid)?.is_none_or(|p| p.pr_per_subtask != Some(true))
        {
            return Err(validation(
                "PRs are chosen from the top of the tree down; set prPerSubtask on the task above this one first",
            ));
        }
        if let Some(b) = before {
            let own = usize::from(b.parent_id.is_none());
            let below: Vec<String> = subtree_ids(conn, &b.id)?.into_iter().skip(own).collect();
            if !worktrees_of(conn, &below)?.is_empty() {
                return Err(conflict(format!(
                    "prPerSubtask cannot change: {} or a subtask of it already has a branch",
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

pub(super) fn live_runs_in(conn: &Connection, task_ids: &[String]) -> Result<Vec<String>> {
    Ok(runs_of_tasks(conn, task_ids)?
        .into_iter()
        .filter(|r| !r.run.state.is_terminal())
        .map(|r| r.run.id)
        .collect())
}

pub(super) fn refuse_live_runs(live: &[String]) -> Result<()> {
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
pub(super) fn refuse_new_deadlock(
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
pub(super) fn refuse_bad_option(parent: Option<&Task>, phase: Option<TaskPhase>) -> Result<()> {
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
