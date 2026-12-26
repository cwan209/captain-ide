//! Splits and merges subtasks of a tree that may be at work already (Luke 12/26: the leader may
//! judge while the work goes on). What is built stays the same: criteria move as they stand, and
//! what waited for the old piece waits for the new ones.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::checks::{refuse_new_deadlock, root_of};
use super::{
    TaskResult, archive_ids, cas_load, criteria, refuse_cycle, remove_dep_row, reopen_above,
    resolve_task, write_change,
};
use crate::domains::asks::{TASK_ARCHIVED, dismiss_open_asks};
use crate::domains::comments;
use crate::domains::runs::runs_of_tasks;
use crate::domains::tasks::rows::{
    all_deps, all_tasks, children_of, insert_task, load_task, subtree_ids,
};
use crate::error::{ErrorExt, conflict, validation};
use crate::model::{Reshaped, ReshapedHow, Size, Task, TaskDep, TaskIntent, TaskPhase, TaskVerify};
use crate::sql::{execute, object};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};
use captain_protocol::IdKind;

/// An agent splits or merges a piece that is worked on this often at most, and as often in a small
/// tree in all: each time costs a worker its bearings, and a tree that needs more had the wrong plan.
const PER_TASK: usize = 2;
const PER_TREE: usize = 4;
/// Before the work it costs nothing (real Claude 12/26: putting a plan right at the start used up
/// what was left for later), but it has to end.
const PER_TASK_IN_ALL: usize = 4;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitParams {
    pub id: String,
    /// The criteria that stay get new numbers: a second split by the old ones took the wrong ones.
    pub expect_version: i64,
    pub title: String,
    pub criteria: Vec<usize>,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitResult {
    pub task: Task,
    pub from: Task,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeParams {
    pub id: String,
    pub into: String,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
}

fn worked_on(conn: &Connection, id: &str) -> Result<bool> {
    Ok(!runs_of_tasks(conn, &[id.to_owned()])?.is_empty())
}

/// A subtask one worker does, with work left.
fn refuse_unfit(conn: &Connection, t: &Task) -> Result<()> {
    let why = if t.parent_id.is_none() {
        "is a tree of its own, not a subtask"
    } else if t.archived_at.is_some() {
        "is archived"
    } else if t.is_option {
        "is a plan option"
    } else if children_of(conn, Some(&t.id))?
        .iter()
        .any(|c| c.archived_at.is_none())
    {
        "has subtasks: split or merge those"
    } else if t.intent != TaskIntent::Todo {
        return Err(conflict(format!(
            "\"{}\" is {}, not to do",
            t.title,
            t.intent.as_str()
        ))
        .hint("leave it as it is; new work is a new subtask"));
    } else {
        return Ok(());
    };
    Err(validation(format!("\"{}\" {why}", t.title)))
}

/// What holds an agent back; the person and Captain for them do as they like. Within a draft the
/// leader still writes the plan.
fn refuse_agent(ctx: &Ctx, conn: &Connection, touched: &[&Task], under_way: bool) -> Result<()> {
    let Some(first) = touched.first() else {
        return Ok(());
    };
    if !ctx.actor.starts_with("run:") || first.phase != TaskPhase::Approved {
        return Ok(());
    }
    if let Some(parent) = &first.parent_id
        && load_task(conn, parent)?.pr_per_subtask == Some(true)
    {
        return Err(conflict(
            "each of these subtasks is a PR the person approved, so their number is not yours to change",
        )
        .hint("leave them, or ask the person: capi ask create \"<question>\" --route-to user"));
    }
    for t in touched {
        let worked = t.reshaped.iter().filter(|r| r.under_way).count();
        if t.reshaped.len() >= PER_TASK_IN_ALL || (under_way && worked >= PER_TASK) {
            return Err(conflict(format!(
                "\"{}\" was split or merged {} times already",
                t.title,
                t.reshaped.len()
            ))
            .hint("leave it as it is and let the work go on"));
        }
    }
    if !under_way {
        return Ok(());
    }
    let tree = subtree_ids(conn, &root_of(conn, first)?.id)?;
    let all = all_tasks(conn)?;
    let below = || all.iter().filter(|t| tree.contains(&t.id));
    let times = below()
        .flat_map(|t| &t.reshaped)
        .filter(|r| r.under_way && r.how != ReshapedHow::SplitInto)
        .count();
    let most = PER_TREE.max(below().count() / 3);
    if times >= most {
        return Err(conflict(format!(
            "this tree was split and merged {times} times while it was worked on"
        ))
        .hint("leave the rest as it is and let the work go on"));
    }
    Ok(())
}

/// Written on approved work only: before that the plan is what the person sees.
fn note(t: &Task, how: ReshapedHow, other: &Task, why: &str, under_way: bool) -> Vec<Reshaped> {
    let mut all = t.reshaped.clone();
    if t.phase == TaskPhase::Approved {
        all.push(Reshaped {
            how,
            task_id: other.id.clone(),
            title: other.title.clone(),
            why: why.trim().to_owned(),
            under_way,
        });
    }
    all
}

fn add_dep(tx: &mut Tx<'_>, dep: &TaskDep) -> Result<()> {
    let known = all_deps(tx.conn)?
        .into_iter()
        .any(|d| d.blocker_id == dep.blocker_id && d.blocked_id == dep.blocked_id);
    if known {
        return Ok(());
    }
    refuse_cycle(tx.conn, dep)?;
    execute(
        tx.conn,
        "INSERT INTO task_deps (blocker_id, blocked_id, until_merged, handed_on)
         VALUES (?1, ?2, ?3, ?4)",
        &[
            &dep.blocker_id,
            &dep.blocked_id,
            &dep.until_merged,
            &dep.handed_on,
        ],
    )?;
    tx.emit(
        "task.deps_changed",
        "task",
        &dep.blocked_id,
        object(json!({ "added": dep })),
    )?;
    Ok(())
}

/// What waits for `from`, and what it waits for, holds for `to` as well.
fn share_waits(tx: &mut Tx<'_>, deps: &[TaskDep], from: &str, to: &str) -> Result<()> {
    for d in deps {
        let mut d = d.clone();
        if d.blocker_id == from {
            // It began on what was handed on: a wait now would tell it nothing.
            if d.handed_on.take().is_some() && worked_on(tx.conn, &d.blocked_id)? {
                continue;
            }
            to.clone_into(&mut d.blocker_id);
        } else if d.blocked_id == from {
            to.clone_into(&mut d.blocked_id);
        } else {
            continue;
        }
        // One of the two waited for the other.
        if d.blocker_id != d.blocked_id {
            add_dep(tx, &d)?;
        }
    }
    Ok(())
}

/// Only what nobody worked on goes into another, and it does not stop work that goes on.
fn refuse_late(conn: &Connection, gone: &Task, into: &Task, deps: &[TaskDep]) -> Result<()> {
    if worked_on(conn, &gone.id)? {
        return Err(
            conflict(format!("a worker was on \"{}\" already", gone.title))
                .hint("put the one nobody worked on into it, or leave both"),
        );
    }
    if !worked_on(conn, &into.id)? {
        return Ok(());
    }
    for d in deps {
        if d.blocked_id == gone.id
            && d.blocker_id != into.id
            && load_task(conn, &d.blocker_id)?.intent != TaskIntent::Done
        {
            return Err(conflict(format!(
                "\"{}\" still waits for another task, and \"{}\" is being worked on",
                gone.title, into.title
            ))
            .hint("leave both as they are"));
        }
    }
    Ok(())
}

/// The order of a task right behind `t`.
fn ord_behind(conn: &Connection, t: &Task) -> Result<f64> {
    let next = children_of(conn, t.parent_id.as_deref())?
        .into_iter()
        .map(|s| s.ord)
        .find(|o| *o > t.ord);
    Ok(next.map_or(t.ord + 1.0, |n| f64::midpoint(t.ord, n)))
}

impl Core {
    pub fn task_split(&mut self, ctx: &Ctx, p: &SplitParams) -> Result<CommandOutput<SplitResult>> {
        self.command("task.split", ctx, p, |tx| {
            let conn = tx.conn;
            let before = cas_load(conn, &p.id, p.expect_version)?;
            refuse_unfit(conn, &before)?;
            let under_way = worked_on(conn, &before.id)?;
            refuse_agent(ctx, conn, &[&before], under_way)?;
            let Some(cut) = criteria::cut(&before, &p.title, &p.criteria, p.left.as_deref()) else {
                return Err(validation(format!(
                    "\"{}\" has {} acceptance criteria: name the ones that move by \
                     number, and leave at least one",
                    before.title,
                    criteria::read(&before.acceptance).len()
                )));
            };
            let new = Task {
                id: tx.new_id(IdKind::Task)?,
                ord: ord_behind(conn, &before)?,
                title: p.title.clone(),
                brief: p.brief.clone(),
                acceptance: cut.gone,
                model: p.model.clone().or_else(|| before.model.clone()),
                effort: p.effort.clone().or_else(|| before.effort.clone()),
                size: p.size,
                leader_run_id: None,
                picked_run_id: None,
                reshaped: note(
                    &Task {
                        reshaped: Vec::new(),
                        ..before.clone()
                    },
                    ReshapedHow::SplitFrom,
                    &before,
                    &p.why,
                    under_way,
                ),
                version: 0,
                created_at: tx.now().to_owned(),
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            let from = Task {
                brief: cut.brief,
                acceptance: cut.kept,
                reshaped: note(&before, ReshapedHow::SplitInto, &new, &p.why, under_way),
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            let said = comments::open_on(conn, &before)?;
            insert_task(conn, &new)?;
            tx.emit(
                "task.created",
                "task",
                &new.id,
                object(json!({ "task": new })),
            )?;
            write_change(tx, "task.updated", &before, &from)?;
            said.settle(tx, &[&from, &new])?;
            share_waits(tx, &all_deps(conn)?, &before.id, &new.id)?;
            if p.after == Some(true) {
                add_dep(
                    tx,
                    &TaskDep {
                        blocker_id: before.id.clone(),
                        blocked_id: new.id.clone(),
                        until_merged: None,
                        handed_on: None,
                    },
                )?;
            }
            reopen_above(tx, std::slice::from_ref(&new.id))?;
            Ok(SplitResult { task: new, from })
        })
    }

    pub fn task_merge(&mut self, ctx: &Ctx, p: &MergeParams) -> Result<CommandOutput<TaskResult>> {
        self.command("task.merge", ctx, p, |tx| {
            let conn = tx.conn;
            let gone = resolve_task(conn, &p.id)?;
            let before = resolve_task(conn, &p.into)?;
            refuse_unfit(conn, &gone)?;
            refuse_unfit(conn, &before)?;
            if gone.id == before.id
                || gone.parent_id != before.parent_id
                || gone.phase != before.phase
            {
                return Err(validation(
                    "only two subtasks of the same task, both approved or both drafts, can become \
                     one",
                ));
            }
            let under_way = worked_on(conn, &before.id)?;
            refuse_agent(ctx, conn, &[&gone, &before], under_way)?;
            let deps = all_deps(conn)?;
            refuse_late(conn, &gone, &before, &deps)?;
            let (acceptance, brief) = criteria::together(&before, &gone);
            let after = Task {
                title: p.title.clone().unwrap_or_else(|| before.title.clone()),
                brief,
                acceptance,
                size: p.size.or(before.size),
                verify: if gone.verify == Some(TaskVerify::Own) {
                    gone.verify
                } else {
                    before.verify
                },
                reshaped: note(&before, ReshapedHow::Merged, &gone, &p.why, under_way),
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            for d in deps
                .iter()
                .filter(|d| d.blocked_id == gone.id || d.blocker_id == gone.id)
            {
                remove_dep_row(tx, d)?;
            }
            share_waits(tx, &deps, &gone.id, &before.id)?;
            let said = [&gone, &before].map(|t| comments::open_on(conn, t));
            // Cancelled as well: taken out of the archive again, it does not start beside the other.
            let dropped = Task {
                intent: TaskIntent::Cancelled,
                version: gone.version + 1,
                updated_at: tx.now().to_owned(),
                ..gone.clone()
            };
            write_change(tx, "task.updated", &gone, &dropped)?;
            let ids = std::slice::from_ref(&gone.id);
            let archived = archive_ids(tx, ids)?;
            dismiss_open_asks(tx, ids, TASK_ARCHIVED)?;
            let now = tx.now().to_owned();
            tx.emit(
                "task.archived",
                "task",
                &gone.id,
                object(json!({ "ids": archived, "archivedAt": now })),
            )?;
            write_change(tx, "task.updated", &before, &after)?;
            for of_one in said {
                of_one?.settle(tx, &[&after])?;
            }
            refuse_new_deadlock(conn, &all_tasks(conn)?, &all_deps(conn)?, "this merge")?;
            Ok(TaskResult { task: after })
        })
    }
}
