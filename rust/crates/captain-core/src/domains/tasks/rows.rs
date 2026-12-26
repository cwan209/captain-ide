use rusqlite::Connection;
use rusqlite::types::Value as SqlValue;
use serde_json::Value;

use super::scope::Scope;
use crate::Result;
use crate::error::{OrInternal, not_found};
use crate::model::{Task, TaskDep};
use crate::sql::{
    Obj, insert_row, pluck_strings, query, select, select_one, to_columns, to_obj, update_row,
};

pub(crate) const COLUMNS: &[&str] = &[
    "id",
    "parent_id",
    "ord",
    "title",
    "brief",
    "acceptance",
    "phase",
    "archived_at",
    "intent",
    "model",
    "effort",
    "size",
    "leader_run_id",
    "picked_run_id",
    "repo",
    "is_option",
    "no_repo",
    "pr_per_subtask",
    "verify",
    "reshaped",
    "version",
    "created_at",
    "updated_at",
];

const SELECT: &str = "SELECT id, parent_id, ord, title, brief, acceptance, phase, archived_at, intent, \
    model, effort, size, leader_run_id, picked_run_id, repo, is_option, no_repo, \
    pr_per_subtask, verify, reshaped, version, created_at, updated_at FROM tasks";

pub(crate) fn find_task(conn: &Connection, id: &str) -> Result<Option<Task>> {
    select_one(conn, &format!("{SELECT} WHERE id = ?1"), &[&id])
}

pub(crate) fn load_task(conn: &Connection, id: &str) -> Result<Task> {
    find_task(conn, id)?.ok_or_else(|| not_found(format!("no task {id}")))
}

pub(crate) fn all_tasks(conn: &Connection) -> Result<Vec<Task>> {
    tasks_in(conn, &Scope::ALL)
}

pub(super) fn tasks_in(conn: &Connection, scope: &Scope) -> Result<Vec<Task>> {
    let part = scope.and("id");
    let sql = format!("{SELECT} WHERE 1{part} ORDER BY parent_id, ord, id");
    select(conn, &sql, &scope.params())
}

pub(crate) fn children_of(conn: &Connection, parent_id: Option<&str>) -> Result<Vec<Task>> {
    select(
        conn,
        &format!("{SELECT} WHERE parent_id IS ?1 ORDER BY ord, id"),
        &[&parent_id],
    )
}

/// The one field that is a list stands in its column as JSON text ([`Task::reshaped`] reads both).
pub(crate) fn columns(obj: &Obj) -> Result<Vec<(String, SqlValue)>> {
    match obj.get("reshaped") {
        Some(list @ Value::Array(_)) => {
            let mut obj = obj.clone();
            obj.insert("reshaped".into(), Value::String(list.to_string()));
            to_columns(&obj, COLUMNS)
        }
        _ => to_columns(obj, COLUMNS),
    }
}

pub(crate) fn insert_task(conn: &Connection, task: &Task) -> Result<()> {
    insert_row(conn, "tasks", &columns(&to_obj(task)?)?)
}

pub(crate) fn write_task(conn: &Connection, id: &str, patch: &Obj) -> Result<()> {
    update_row(conn, "tasks", id, &columns(patch)?)
}

/// The task and all its descendants, root first.
pub(crate) fn subtree_ids(conn: &Connection, root_id: &str) -> Result<Vec<String>> {
    pluck_strings(
        conn,
        "WITH RECURSIVE sub(id, depth) AS (
           SELECT id, 0 FROM tasks WHERE id = ?1
           UNION ALL SELECT t.id, sub.depth + 1 FROM tasks t JOIN sub ON t.parent_id = sub.id
         ) SELECT id FROM sub ORDER BY depth",
        &[&root_id],
    )
}

pub(crate) fn all_deps(conn: &Connection) -> Result<Vec<TaskDep>> {
    deps_in(conn, &Scope::ALL)
}

/// Both ends are in the scope when one is.
pub(super) fn deps_in(conn: &Connection, scope: &Scope) -> Result<Vec<TaskDep>> {
    query(
        conn,
        &format!(
            "SELECT blocker_id, blocked_id, until_merged, handed_on FROM task_deps WHERE 1{} ORDER BY blocker_id, blocked_id",
            scope.and("blocked_id")
        ),
        &scope.params(),
        |r| {
            Ok(TaskDep {
                blocker_id: r.get(0).or_internal()?,
                blocked_id: r.get(1).or_internal()?,
                until_merged: r.get(2).or_internal()?,
                handed_on: r.get(3).or_internal()?,
            })
        },
    )
}

/// Levels above a task: 0 for a top-level task (the tree-depth limit, §10.4).
pub(crate) fn depth_of(conn: &Connection, id: &str) -> Result<i64> {
    let v: Option<i64> = conn
        .query_row(
            "WITH RECURSIVE up(id, parent_id, n) AS (
               SELECT id, parent_id, 0 FROM tasks WHERE id = ?1
               UNION ALL SELECT t.id, t.parent_id, up.n + 1 FROM tasks t JOIN up ON t.id = up.parent_id
             ) SELECT max(n) FROM up",
            [id],
            |r| r.get(0),
        )
        .or_internal()?;
    v.ok_or_else(|| not_found(format!("no task {id}")))
}
