//! `task_delete`: takes a tree out of the database and keeps what it cost.

use std::collections::HashSet;

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde_json::json;

use super::{
    DeleteParams, DeleteResult, DeleteRoot, count, live_runs_in, refuse_live_runs, resolve_task,
};
use crate::domains::cleanup::{CleanupItem, CleanupItemKind, CleanupJob, CleanupState, insert_job};
use crate::domains::lessons::forget_tasks;
use crate::domains::runs::{runs_of_tasks, select_runs, write_run_obj};
use crate::domains::tasks::rows::subtree_ids;
use crate::domains::trials::retire_trials;
use crate::domains::worktrees::worktrees_of;
use crate::error::OrInternal;
use crate::sql::{execute, object, pluck_strings, query};
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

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

impl Core {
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
                      coalesce(json_extract(payload, '$.added.blockerId'), json_extract(payload, '$.removed.blockerId'),
                        json_extract(payload, '$.merged.blockerId'), json_extract(payload, '$.waits.blockerId'),
                        json_extract(payload, '$.handed.blockerId'))
                        IN (SELECT value FROM json_each(?1))
                   OR coalesce(json_extract(payload, '$.added.blockedId'), json_extract(payload, '$.removed.blockedId'),
                        json_extract(payload, '$.merged.blockedId'), json_extract(payload, '$.waits.blockedId'),
                        json_extract(payload, '$.handed.blockedId'))
                        IN (SELECT value FROM json_each(?1))))",
                &[&tasks_json, &runs_json, &asks_json, &subs_json],
            )?;

            let lessons = forget_tasks(tx, &tasks_json, p.drop_lessons == Some(true))?;
            let conn = tx.conn;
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
                lessons,
            };
            let mut tombstone = object(json!({
                "title": root.title,
                "tasks": result.tasks,
                "runs": result.runs,
                "asks": result.asks,
                "eventsPurged": result.events_purged,
            }));
            // Money spent stays spent (#255): the rollups (session_costs) read it from here.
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
