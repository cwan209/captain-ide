//! Work that others can build on before its task is done. A subtask went on with its tests for
//! twenty minutes after its last line of code, and all that waited for the code stood still (three
//! real plans, 12/26: one or two workers at once, whatever the plan allowed).

use captain_protocol::IdKind;
use rusqlite::Connection;

use super::HandedOnParams;
use super::after_merge::{on_record, set_dep};
use crate::domains::tasks::rows::load_task;
use crate::error::OrInternal as _;
use crate::model::{Task, TaskDep, TaskIntent};
use crate::sql::{query, resolve_id};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

/// The tasks that wait for `id` itself, not for a part it is in, and have not begun.
pub(in crate::domains::tasks) fn waiting_for(conn: &Connection, id: &str) -> Result<Vec<Task>> {
    let ids: Vec<String> = query(
        conn,
        "SELECT t.id FROM task_deps d JOIN tasks t ON t.id = d.blocked_id
         WHERE d.blocker_id = ?1 AND d.handed_on IS NULL AND d.until_merged IS NULL
           AND t.archived_at IS NULL AND t.intent NOT IN ('done', 'cancelled')
         ORDER BY t.ord, t.id",
        &[&id as &dyn rusqlite::ToSql],
        |r| r.get(0).or_internal(),
    )?;
    ids.iter().map(|id| load_task(conn, id)).collect()
}

/// A worker on a task that others wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitedFor {
    pub task: String,
    pub run: String,
    pub since: Option<String>,
    /// Those that could start if it were not for this task alone: id and title.
    pub alone: Vec<(String, String)>,
}

/// Those that `id` holds up and nothing else does.
fn held_up_by(conn: &Connection, id: &str) -> Result<Vec<(String, String)>> {
    query(
        conn,
        "WITH RECURSIVE up(task, id) AS (
           SELECT t.id, t.id FROM task_deps d JOIN tasks t ON t.id = d.blocked_id
           WHERE d.blocker_id = ?1 AND d.handed_on IS NULL AND d.until_merged IS NULL
             AND t.archived_at IS NULL AND t.phase = 'approved' AND t.intent = 'todo'
           UNION SELECT up.task, t.parent_id FROM up JOIN tasks t ON t.id = up.id
           WHERE t.parent_id IS NOT NULL)
         SELECT t.id, t.title FROM tasks t
         WHERE t.id IN (SELECT task FROM up) AND NOT EXISTS (
           SELECT 1 FROM up JOIN task_deps d ON d.blocked_id = up.id
           JOIN tasks b ON b.id = d.blocker_id
           WHERE up.task = t.id AND d.blocker_id <> ?1
             AND (d.until_merged = 1 OR (d.handed_on IS NULL AND b.intent <> 'done')))
         ORDER BY t.ord, t.id",
        &[&id as &dyn rusqlite::ToSql],
        |r| Ok((r.get(0).or_internal()?, r.get(1).or_internal()?)),
    )
}

/// The unfinished tasks that handed something on to `id` or to a part it is in.
fn givers(conn: &Connection, id: &str) -> Result<Vec<Task>> {
    let ids: Vec<String> = query(
        conn,
        "WITH RECURSIVE up(id) AS (
           SELECT ?1 UNION SELECT t.parent_id FROM up JOIN tasks t ON t.id = up.id
           WHERE t.parent_id IS NOT NULL)
         SELECT DISTINCT b.id FROM up JOIN task_deps d ON d.blocked_id = up.id
         JOIN tasks b ON b.id = d.blocker_id
         WHERE d.handed_on = 1 AND b.archived_at IS NULL
           AND b.intent NOT IN ('done', 'cancelled')
         ORDER BY b.ord, b.id",
        &[&id as &dyn rusqlite::ToSql],
        |r| r.get(0).or_internal(),
    )?;
    ids.iter().map(|id| load_task(conn, id)).collect()
}

/// Whether an unfinished task builds on `id` or on a part it is in, begun or not. Not one that waits
/// for the whole tree: that starts no sooner.
fn is_waited_for(conn: &Connection, id: &str) -> Result<bool> {
    let found: Vec<i64> = query(
        conn,
        "WITH RECURSIVE up(id) AS (
           SELECT ?1 UNION SELECT t.parent_id FROM up JOIN tasks t ON t.id = up.id
           WHERE t.parent_id IS NOT NULL)
         SELECT 1 FROM up JOIN tasks own ON own.id = up.id
         JOIN task_deps d ON d.blocker_id = up.id JOIN tasks t ON t.id = d.blocked_id
         WHERE own.parent_id IS NOT NULL AND t.archived_at IS NULL
           AND t.intent NOT IN ('done', 'cancelled') LIMIT 1",
        &[&id as &dyn rusqlite::ToSql],
        |r| r.get(0).or_internal(),
    )?;
    Ok(!found.is_empty())
}

/// Paused or stuck, `task` itself or a part it is in.
fn stands_still(conn: &Connection, task: &Task) -> Result<bool> {
    let mut at = task.clone();
    loop {
        if at.intent == TaskIntent::Blocked || at.intent == TaskIntent::Cancelled {
            return Ok(true);
        }
        let Some(up) = &at.parent_id else {
            return Ok(false);
        };
        at = load_task(conn, up)?;
    }
}

impl Core {
    /// The workers at work on a task that others wait for, but for those of an eval.
    pub fn tasks_waited_for(&self) -> Result<Vec<WaitedFor>> {
        let rows: Vec<(String, String, Option<String>)> = query(
            &self.conn,
            "SELECT r.task_id, r.id, r.started_at FROM runs r JOIN tasks t ON t.id = r.task_id
             WHERE r.role = 'worker' AND r.state = 'working' AND r.trial_id IS NULL
               AND t.intent NOT IN ('done', 'cancelled')
             ORDER BY r.id",
            &[],
            |r| {
                Ok((
                    r.get(0).or_internal()?,
                    r.get(1).or_internal()?,
                    r.get(2).or_internal()?,
                ))
            },
        )?;
        let mut out = Vec::new();
        for (task, run, since) in rows {
            if waiting_for(&self.conn, &task)?.is_empty() {
                continue;
            }
            let alone = held_up_by(&self.conn, &task)?;
            out.push(WaitedFor {
                task,
                run,
                since,
                alone,
            });
        }
        Ok(out)
    }

    /// The tasks that could start once this one hands on what they need.
    pub fn task_waiting_for(&self, r: &str) -> Result<Vec<Task>> {
        waiting_for(&self.conn, &resolve_id(&self.conn, IdKind::Task, r)?)
    }

    /// The tasks that handed on to `id` what it needs of them.
    pub fn task_handed_to(&self, id: &str) -> Result<Vec<String>> {
        query(
            &self.conn,
            "SELECT blocker_id FROM task_deps WHERE blocked_id = ?1 AND handed_on = 1",
            &[&id as &dyn rusqlite::ToSql],
            |r| r.get(0).or_internal(),
        )
    }

    /// The titles of the unfinished tasks whose first part `id`, or a part it is in, started from:
    /// the rest of them is still to come.
    pub fn task_rest_to_come(&self, id: &str) -> Result<Vec<String>> {
        Ok(givers(&self.conn, id)?
            .into_iter()
            .map(|t| t.title)
            .collect())
    }

    /// The same for a task that nobody waits for: handing it over before they are there helps no one,
    /// and what it checked was not the whole. A closing task did so, and the leader had the whole
    /// checked once more (real run, 12/26: 12 of 77 minutes). One that stands still holds nothing up.
    pub fn task_too_early(&self, id: &str) -> Result<Vec<String>> {
        if is_waited_for(&self.conn, id)? {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for t in givers(&self.conn, id)? {
            if !stands_still(&self.conn, &t)? {
                out.push(t.title);
            }
        }
        Ok(out)
    }

    /// Every open task that has a [`Self::task_rest_to_come`].
    pub fn tasks_with_rest(&self) -> Result<Vec<String>> {
        query(
            &self.conn,
            "WITH RECURSIVE below(id) AS (
               SELECT d.blocked_id FROM task_deps d JOIN tasks b ON b.id = d.blocker_id
               WHERE d.handed_on = 1 AND b.archived_at IS NULL
                 AND b.intent NOT IN ('done', 'cancelled')
               UNION SELECT t.id FROM tasks t JOIN below ON t.parent_id = below.id)
             SELECT t.id FROM tasks t JOIN below USING (id)
             WHERE t.archived_at IS NULL AND t.intent = 'todo'",
            &[],
            |r| r.get(0).or_internal(),
        )
    }

    /// What `p.to` need of `p.id` is on the branch they start from. Daemon-internal: it merged it.
    pub fn task_handed_on(
        &mut self,
        ctx: &Ctx,
        p: &HandedOnParams,
    ) -> Result<CommandOutput<Vec<TaskDep>>> {
        self.command("task.handedOn", ctx, p, |tx| {
            let mut out = Vec::new();
            // Finished while git merged: nobody waits for it any more.
            let intent = load_task(tx.conn, &p.id)?.intent;
            if matches!(intent, TaskIntent::Done | TaskIntent::Cancelled) {
                return Ok(out);
            }
            for to in &p.to {
                let dep = TaskDep {
                    blocker_id: p.id.clone(),
                    blocked_id: to.clone(),
                    until_merged: None,
                    handed_on: None,
                };
                let Some(mut dep) = on_record(tx.conn, &dep)?.filter(|d| d.handed_on.is_none())
                else {
                    continue;
                };
                dep.handed_on = Some(true);
                set_dep(tx, &dep, "handed")?;
                out.push(dep);
            }
            Ok(out)
        })
    }
}
