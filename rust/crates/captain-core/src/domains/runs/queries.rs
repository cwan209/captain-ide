//! Reading runs, and what they cost.

use captain_protocol::IdKind;
use rusqlite::ToSql;

use super::{
    ByRole, RunCostResult, RunGet, RunListParams, RunPage, is_full_id, load_run, select_runs,
    session_costs,
};
use crate::error::{OrInternal, validation};
use crate::model::{CostSum, Run, RunRecord, RunState};
use crate::sql::{query, resolve_id, sql_to_json};
use crate::{Core, Result};

impl Core {
    pub fn run_get(&self, r: &str) -> Result<RunGet> {
        Ok(RunGet {
            run: load_run(&self.conn, &resolve_id(&self.conn, IdKind::Run, r)?)?.run,
        })
    }

    /// Internal view, with process details, for the daemon.
    pub fn run_record(&self, r: &str) -> Result<RunRecord> {
        load_run(&self.conn, &resolve_id(&self.conn, IdKind::Run, r)?)
    }

    /// Newest first; the cursor is the last id of the previous page (ids sort by creation time).
    pub fn run_list(&self, p: &RunListParams) -> Result<RunPage> {
        let mut where_: Vec<String> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        if let Some(t) = &p.task_id {
            args.push(resolve_id(&self.conn, IdKind::Task, t)?);
            where_.push(format!("task_id = ?{}", args.len()));
        }
        let states: Option<Vec<RunState>> = if p.live == Some(true) {
            Some(
                RunState::ALL
                    .iter()
                    .copied()
                    .filter(|s| s.is_live())
                    .collect(),
            )
        } else {
            p.states.clone()
        };
        if let Some(states) = states {
            let marks: Vec<String> = states
                .iter()
                .map(|s| {
                    args.push(s.as_str().to_owned());
                    format!("?{}", args.len())
                })
                .collect();
            where_.push(format!(
                "state IN ({})",
                if marks.is_empty() {
                    "NULL".to_owned()
                } else {
                    marks.join(", ")
                }
            ));
        }
        if let Some(c) = &p.cursor {
            if !is_full_id(c, "r") {
                return Err(validation("bad cursor"));
            }
            args.push(c.clone());
            where_.push(format!("id < ?{}", args.len()));
        }
        let limit = p.limit.unwrap_or(50);
        let sql = format!(
            "{}{} ORDER BY id DESC LIMIT {}",
            if where_.is_empty() { "" } else { "WHERE " },
            where_.join(" AND "),
            limit.saturating_add(1)
        );
        let params: Vec<&dyn ToSql> = args.iter().map(|a| a as &dyn ToSql).collect();
        let rows = select_runs(&self.conn, &sql, &params)?;
        let n = usize::try_from(limit).unwrap_or(0).min(rows.len());
        let more = rows.len() > n;
        let items: Vec<Run> = rows.into_iter().take(n).map(|r| r.run).collect();
        let next_cursor = if more {
            items.last().map(|r| r.id.clone())
        } else {
            None
        };
        Ok(RunPage { items, next_cursor })
    }

    /// Runs that hold or wait for a process: what the reconciler checks at startup (§7.3).
    pub fn runs_active(&self) -> Result<Vec<RunRecord>> {
        select_runs(
            &self.conn,
            // The states alone are in an index: the few live rows are read, not every run ever made.
            "WHERE rowid IN (SELECT rowid FROM runs
               WHERE state NOT IN ('exited', 'killed', 'interrupted')) ORDER BY id",
            &[],
        )
    }

    /// Socket identity (§10.4): the token an agent's `capi` presents → its run. Live runs only.
    pub fn run_by_token(&self, token: &str) -> Result<Option<RunRecord>> {
        if token.is_empty() {
            return Ok(None);
        }
        Ok(select_runs(
            &self.conn,
            "WHERE run_token = ?1 AND state NOT IN ('exited', 'killed', 'interrupted')",
            &[&token],
        )?
        .into_iter()
        .next())
    }

    /// Session costs summed by role. A task's subtree includes archived children: hiding work
    /// does not refund it.
    pub fn run_cost(&self, task_id: Option<&str>) -> Result<RunCostResult> {
        let read = |r: &rusqlite::Row<'_>| -> Result<(String, i64, f64, bool, i64)> {
            Ok((
                r.get(0).or_internal()?,
                r.get::<_, Option<i64>>(1).or_internal()?.unwrap_or(0),
                sql_to_json(r.get_ref(2).or_internal()?)?
                    .as_f64()
                    .unwrap_or(0.0),
                r.get::<_, Option<i64>>(3).or_internal()? == Some(1),
                r.get::<_, Option<i64>>(4).or_internal()?.unwrap_or(0),
            ))
        };
        let costs = session_costs("");
        let rows = match task_id {
            None => query(
                &self.conn,
                &format!(
                    "SELECT role, role = 'captain' AS no_task, sum(usd) AS usd, max(est) AS est, sum(n) AS n
                     FROM ({costs}) GROUP BY role"
                ),
                &[],
                read,
            )?,
            Some(t) => {
                let id = resolve_id(&self.conn, IdKind::Task, t)?;
                query(
                    &self.conn,
                    &format!(
                        "WITH RECURSIVE sub(id) AS (
                           SELECT ?1 UNION ALL SELECT t.id FROM tasks t JOIN sub ON t.parent_id = sub.id
                         )
                         SELECT role, 0 AS no_task, sum(usd) AS usd, max(est) AS est, sum(n) AS n
                         FROM ({costs}) WHERE task_id IN (SELECT id FROM sub) GROUP BY role"
                    ),
                    &[&id],
                    read,
                )?
            }
        };
        let zero = || CostSum {
            usd: 0.0,
            is_estimate: false,
            sessions: 0,
        };
        let add = |into: &mut CostSum, usd: f64, est: bool, n: i64| {
            into.usd += usd;
            into.is_estimate |= est;
            into.sessions += n;
        };
        let mut by_role = ByRole {
            captain: zero(),
            leader: zero(),
            worker: zero(),
            verifier: zero(),
        };
        let mut tasks = zero();
        let mut captain = zero();
        for (role, no_task, usd, est, n) in rows {
            let slot = match role.as_str() {
                "captain" => &mut by_role.captain,
                "leader" => &mut by_role.leader,
                "worker" => &mut by_role.worker,
                "verifier" => &mut by_role.verifier,
                other => return Err(crate::error::internal(format!("unknown role {other}"))),
            };
            add(slot, usd, est, n);
            // Captain's runs have no task; anything else is task work, even once its task is deleted.
            add(
                if no_task == 1 {
                    &mut captain
                } else {
                    &mut tasks
                },
                usd,
                est,
                n,
            );
        }
        Ok(RunCostResult {
            tasks,
            captain: task_id.is_none().then_some(captain),
            by_role,
        })
    }
}
