//! What waits for what: until a task is done, or until the person merged its PR ("do it once I have
//! merged this", real Claude, 12/24: Captain asked to be told of the merge and made no task).

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde_json::json;

use super::{AddDepParams, AddDepResult, BlockParams, refuse_cycle, refuse_new_deadlock};
use crate::domains::tasks::rows::{all_deps, all_tasks};

use crate::model::TaskDep;
use crate::sql::{execute, object, resolve_id, scalar};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result};

pub(super) fn on_record(conn: &Connection, dep: &TaskDep) -> Result<Option<TaskDep>> {
    Ok(all_deps(conn)?
        .into_iter()
        .find(|d| d.blocker_id == dep.blocker_id && d.blocked_id == dep.blocked_id))
}

pub(super) fn set_dep(tx: &mut Tx<'_>, dep: &TaskDep, kind: &str) -> Result<()> {
    execute(
        tx.conn,
        "UPDATE task_deps SET until_merged = ?3, handed_on = ?4
         WHERE blocker_id = ?1 AND blocked_id = ?2",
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
        object(json!({ kind: dep })),
    )?;
    Ok(())
}

impl Core {
    pub fn task_add_dep(
        &mut self,
        ctx: &Ctx,
        p: &AddDepParams,
    ) -> Result<CommandOutput<AddDepResult>> {
        let p = BlockParams {
            dep: p.clone(),
            until_merged: false,
        };
        self.task_block(ctx, &p)
    }

    pub fn task_block(
        &mut self,
        ctx: &Ctx,
        p: &BlockParams,
    ) -> Result<CommandOutput<AddDepResult>> {
        self.command("task.addDep", ctx, p, |tx| {
            let conn = tx.conn;
            let dep = TaskDep {
                blocker_id: resolve_id(conn, IdKind::Task, &p.dep.blocker_id)?,
                blocked_id: resolve_id(conn, IdKind::Task, &p.dep.blocked_id)?,
                until_merged: p.until_merged.then_some(true),
                handed_on: None,
            };
            refuse_cycle(conn, &dep)?;
            if let Some(known) = on_record(conn, &dep)? {
                if !p.until_merged || known.until_merged == Some(true) {
                    return Ok(AddDepResult {
                        dep: known,
                        added: false,
                    });
                }
                let dep = TaskDep {
                    handed_on: known.handed_on,
                    ..dep
                };
                set_dep(tx, &dep, "waits")?;
                return Ok(AddDepResult { dep, added: false });
            }
            let mut deps = all_deps(conn)?;
            deps.push(dep.clone());
            refuse_new_deadlock(conn, &all_tasks(conn)?, &deps, "this dependency")?;
            execute(
                conn,
                "INSERT INTO task_deps (blocker_id, blocked_id, until_merged) VALUES (?1, ?2, ?3)",
                &[&dep.blocker_id, &dep.blocked_id, &dep.until_merged],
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

    /// The PR a task waited for is merged. Daemon-internal, not a protocol method.
    pub fn task_dep_merged(&mut self, ctx: &Ctx, dep: &TaskDep) -> Result<CommandOutput<bool>> {
        self.command("task.depMerged", ctx, dep, |tx| {
            let waits = on_record(tx.conn, dep)?.filter(|d| d.until_merged == Some(true));
            let Some(mut dep) = waits else {
                return Ok(false);
            };
            dep.until_merged = Some(false);
            set_dep(tx, &dep, "merged")?;
            Ok(true)
        })
    }

    /// The pairs whose second task still waits for the merge of the first.
    pub fn deps_until_merged(&self) -> Result<Vec<TaskDep>> {
        Ok(all_deps(&self.conn)?
            .into_iter()
            .filter(|d| d.until_merged == Some(true))
            .collect())
    }

    /// Whether the task was to start once a PR is merged, and all of those are.
    pub fn waited_for_merge(&self, task_id: &str) -> Result<bool> {
        let v = scalar(
            &self.conn,
            "SELECT 1 FROM task_deps WHERE blocked_id = ?1 GROUP BY blocked_id
               HAVING count(until_merged) > 0 AND total(until_merged) = 0",
            &[&task_id],
        )?;
        Ok(!v.is_null())
    }
}
