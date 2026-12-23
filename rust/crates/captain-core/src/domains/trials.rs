//! Model trials (§21): one leaf task run by several model/effort variants side by side, each in its
//! own worktree, judged by the same verifier. The daemon starts the runs and verifies them; this
//! module keeps the rows and their events.

mod queries;
mod types;

pub use types::{
    CreateTrialParams, NewTrialVariant, PickParams, StopTrialParams, Trial, TrialFull,
    TrialIdParams, TrialListParams, TrialOut, TrialResultRow, TrialResultsParams, TrialVariantRow,
    TrialVariantSpec, VariantEndParams, VariantRunParams,
};

use captain_protocol::IdKind;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::domains::runs::RunTrial;
use crate::domains::tasks::{load_task, write_change};
use crate::error::{ErrorExt, OrInternal, conflict, not_found, validation};
use crate::model::{Task, TrialCommands, TrialOutcome, TrialState, VerdictResult};
use crate::sql::{execute, insert_row, object, query, resolve_id, scalar, select, select_one};
use crate::tx::{Ctx, Tx};
use crate::{CommandOutput, Core, Result, json as js};

/// §21.4: more variants multiply cost faster than they add insight.
pub const MAX_VARIANTS: usize = 4;

/// A `trials` row as it is stored, and as trial events carry it for replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrialRow {
    id: String,
    task_id: String,
    brief_snapshot: String,
    brief_hash: String,
    base_sha: String,
    #[serde(with = "js::num")]
    budget_usd: f64,
    verifier_model: String,
    state: TrialState,
    picked_variant: Option<i64>,
    pick_reason: Option<String>,
    picked_at: Option<String>,
    created_by: String,
    created_at: String,
    ended_at: Option<String>,
}

const TRIAL_SELECT: &str = "SELECT id, task_id, brief_snapshot, brief_hash, base_sha, budget_usd, \
     verifier_model, state, picked_variant, pick_reason, picked_at, created_by, created_at, ended_at FROM trials";

const VARIANT_SELECT: &str = "SELECT trial_id, variant, model, effort, branch, worktree_path, run_id, \
     outcome, commands, verdict, passed, total, verdict_summary, cost_usd, duration_sec, turns, asks, \
     diff_files, diff_insertions, diff_deletions, ended_at FROM trial_variants";

fn variants_of(conn: &Connection, trial_id: &str) -> Result<Vec<TrialVariantRow>> {
    select(
        conn,
        &format!("{VARIANT_SELECT} WHERE trial_id = ?1 ORDER BY variant"),
        &[&trial_id],
    )
}

fn assemble(conn: &Connection, row: TrialRow) -> Result<TrialFull> {
    let variants = variants_of(conn, &row.id)?;
    Ok(TrialFull {
        trial: Trial {
            variants: variants
                .iter()
                .map(|v| TrialVariantSpec {
                    variant: v.variant,
                    model: v.model.clone(),
                    effort: v.effort.clone(),
                })
                .collect(),
            id: row.id,
            task_id: row.task_id,
            brief_hash: row.brief_hash,
            base_sha: row.base_sha,
            budget_usd: row.budget_usd,
            verifier_model: row.verifier_model,
            state: row.state,
            picked_variant: row.picked_variant,
            pick_reason: row.pick_reason,
            created_by: row.created_by,
            created_at: row.created_at,
            ended_at: row.ended_at,
        },
        brief_snapshot: row.brief_snapshot,
        picked_at: row.picked_at,
        variants,
    })
}

fn find_trial(conn: &Connection, id: &str) -> Result<Option<TrialFull>> {
    select_one::<TrialRow>(conn, &format!("{TRIAL_SELECT} WHERE id = ?1"), &[&id])?
        .map(|r| assemble(conn, r))
        .transpose()
}

fn load_trial(conn: &Connection, r: &str) -> Result<TrialFull> {
    let id = resolve_id(conn, IdKind::Trial, r)?;
    find_trial(conn, &id)?.ok_or_else(|| not_found(format!("no trial {id}")))
}

fn select_trials(
    conn: &Connection,
    where_: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<TrialFull>> {
    select::<TrialRow>(conn, &format!("{TRIAL_SELECT} {where_}"), args)?
        .into_iter()
        .map(|r| assemble(conn, r))
        .collect()
}

/// `run.create` for a variant: the trial exists, belongs to the run's task, and has that variant.
pub(crate) fn check_run_trial(
    conn: &Connection,
    t: &RunTrial,
    task_id: Option<&str>,
) -> Result<RunTrial> {
    let trial = load_trial(conn, &t.trial_id)?;
    if task_id != Some(trial.trial.task_id.as_str()) {
        return Err(validation(format!(
            "trial {} belongs to task {}, not this run's task",
            trial.trial.id, trial.trial.task_id
        )));
    }
    if trial.variant(t.variant).is_none() {
        return Err(validation(format!(
            "trial {} has no variant {}",
            trial.trial.id, t.variant
        )));
    }
    Ok(RunTrial {
        trial_id: trial.trial.id,
        variant: t.variant,
    })
}

pub(crate) const TRIAL_COLUMNS: &[&str] = &[
    "id",
    "task_id",
    "brief_snapshot",
    "brief_hash",
    "base_sha",
    "budget_usd",
    "verifier_model",
    "state",
    "picked_variant",
    "pick_reason",
    "picked_at",
    "created_by",
    "created_at",
    "ended_at",
];

pub(crate) const VARIANT_COLUMNS: &[&str] = &[
    "trial_id",
    "variant",
    "model",
    "effort",
    "branch",
    "worktree_path",
    "run_id",
    "outcome",
    "commands",
    "verdict",
    "passed",
    "total",
    "verdict_summary",
    "cost_usd",
    "duration_sec",
    "turns",
    "asks",
    "diff_files",
    "diff_insertions",
    "diff_deletions",
    "ended_at",
];

/// Every trial event carries the trial's whole state (`row` and `variants`), so a replay of the log
/// rebuilds the trial tables by overwriting (§5.1).
fn emit(tx: &mut Tx<'_>, kind: &str, trial: &TrialFull, extra: Value) -> Result<()> {
    let row = select_one::<TrialRow>(
        tx.conn,
        &format!("{TRIAL_SELECT} WHERE id = ?1"),
        &[&trial.trial.id],
    )?
    .ok_or_else(|| not_found(format!("no trial {}", trial.trial.id)))?;
    let mut payload = object(json!({
        "trialId": trial.trial.id,
        "row": row,
        "variants": trial.variants,
    }));
    if let Value::Object(more) = extra {
        payload.extend(more);
    }
    tx.emit(kind, "task", &trial.trial.task_id, payload)?;
    Ok(())
}

/// A trial whose variants have all ended is done; its results go into `trial_results`.
fn finish_if_all_ended(tx: &mut Tx<'_>, trial: TrialFull) -> Result<TrialFull> {
    if trial.trial.state != TrialState::Running
        || trial
            .variants
            .iter()
            .any(|v| matches!(v.outcome, TrialOutcome::Running | TrialOutcome::Asked))
    {
        return Ok(trial);
    }
    execute(
        tx.conn,
        "UPDATE trials SET state = 'done', ended_at = ?2 WHERE id = ?1",
        &[&trial.trial.id, &tx.now()],
    )?;
    write_results(tx, &trial)?;
    let trial = load_trial(tx.conn, &trial.trial.id)?;
    emit(tx, "trial.done", &trial, json!({}))?;
    Ok(trial)
}

fn write_variant(
    conn: &Connection,
    trial_id: &str,
    p: &VariantEndParams,
    outcome: TrialOutcome,
    ended_at: Option<&str>,
) -> Result<()> {
    execute(
        conn,
        "UPDATE trial_variants SET outcome = ?3,
           commands = coalesce(?4, commands), verdict = coalesce(?5, verdict),
           passed = coalesce(?6, passed), total = coalesce(?7, total),
           verdict_summary = coalesce(?8, verdict_summary), cost_usd = coalesce(?9, cost_usd),
           duration_sec = coalesce(?10, duration_sec), turns = coalesce(?11, turns),
           asks = coalesce(?12, asks), diff_files = coalesce(?13, diff_files),
           diff_insertions = coalesce(?14, diff_insertions),
           diff_deletions = coalesce(?15, diff_deletions), ended_at = ?16
         WHERE trial_id = ?1 AND variant = ?2",
        &[
            &trial_id,
            &p.variant,
            &outcome.as_str(),
            &p.commands.map(TrialCommands::as_str),
            &p.verdict.map(VerdictResult::as_str),
            &p.passed,
            &p.total,
            &p.verdict_summary,
            &p.cost_usd,
            &p.duration_sec,
            &p.turns,
            &p.asks,
            &p.diff_files,
            &p.diff_insertions,
            &p.diff_deletions,
            &ended_at,
        ],
    )?;
    Ok(())
}

fn write_results(tx: &Tx<'_>, trial: &TrialFull) -> Result<()> {
    write_results_in(tx.conn, &trial.trial.id)
}

/// From the stored rows, so a replay writes the same results.
fn write_results_in(conn: &Connection, trial_id: &str) -> Result<()> {
    let trial = load_trial(conn, trial_id)?;
    let size = scalar(
        conn,
        "SELECT size FROM tasks WHERE id = ?1",
        &[&trial.trial.task_id],
    )?;
    let size = size.as_str().map(str::to_owned);
    for v in &trial.variants {
        execute(
            conn,
            "INSERT OR REPLACE INTO trial_results (trial_id, variant, task_id, model, effort, size, outcome,
               verdict, passed, total, cost_usd, duration_sec, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            &[
                &trial.trial.id,
                &v.variant,
                &trial.trial.task_id,
                &v.model,
                &v.effort,
                &size,
                &v.outcome.as_str(),
                &v.verdict.map(VerdictResult::as_str),
                &v.passed,
                &v.total,
                &v.cost_usd,
                &v.duration_sec,
                &trial.trial.created_at,
            ],
        )?;
    }
    Ok(())
}

impl Core {
    /// Record a new trial and its variants (§21.2). The daemon has already frozen the brief and
    /// picked the base commit; worktrees and runs come after this commits.
    pub fn trial_create(
        &mut self,
        ctx: &Ctx,
        p: &CreateTrialParams,
    ) -> Result<CommandOutput<TrialOut>> {
        self.command("trial.create", ctx, p, |tx| {
            let conn = tx.conn;
            let task = load_task(conn, &resolve_id(conn, IdKind::Task, &p.task_id)?)?;
            if task.archived_at.is_some() {
                return Err(conflict(format!("task {} is archived", task.id)));
            }
            if !scalar(
                conn,
                "SELECT 1 FROM tasks WHERE parent_id = ?1 AND archived_at IS NULL LIMIT 1",
                &[&task.id],
            )?
            .is_null()
            {
                return Err(validation(format!("task {} has subtasks", task.id))
                    .hint("trials run leaf tasks only (§21.4): try one of its subtasks"));
            }
            if p.variants.is_empty() || p.variants.len() > MAX_VARIANTS {
                return Err(validation(format!(
                    "a trial has 1 to {MAX_VARIANTS} variants, got {}",
                    p.variants.len()
                )));
            }
            if !(p.budget_usd.is_finite() && p.budget_usd > 0.0) {
                return Err(validation("budgetUsd must be a positive number"));
            }
            let id = match &p.id {
                Some(id) => crate::sql::check_id(id, IdKind::Trial)?,
                None => tx.new_id(IdKind::Trial)?,
            };
            if !scalar(conn, "SELECT 1 FROM trials WHERE id = ?1", &[&id])?.is_null() {
                return Err(conflict(format!("trial {id} already exists")));
            }
            insert_row(
                conn,
                "trials",
                &[
                    ("id".into(), id.clone().into()),
                    ("task_id".into(), task.id.clone().into()),
                    ("brief_snapshot".into(), p.brief_snapshot.clone().into()),
                    ("brief_hash".into(), p.brief_hash.clone().into()),
                    ("base_sha".into(), p.base_sha.clone().into()),
                    ("budget_usd".into(), p.budget_usd.into()),
                    ("verifier_model".into(), p.verifier_model.clone().into()),
                    ("state".into(), TrialState::Running.as_str().to_owned().into()),
                    ("created_by".into(), tx.actor().to_owned().into()),
                    ("created_at".into(), tx.now().to_owned().into()),
                ],
            )?;
            for (i, v) in p.variants.iter().enumerate() {
                let n = i64::try_from(i + 1).unwrap_or(i64::MAX);
                execute(
                    conn,
                    "INSERT INTO trial_variants (trial_id, variant, model, effort, branch, worktree_path)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    &[&id, &n, &v.model, &v.effort, &v.branch, &v.worktree_path],
                )?;
            }
            let trial = load_trial(conn, &id)?;
            emit(tx, "trial.started", &trial, json!({ "trial": trial.trial }))?;
            Ok(TrialOut { trial })
        })
    }

    /// The variant's run has been created.
    pub fn trial_variant_set_run(
        &mut self,
        ctx: &Ctx,
        p: &VariantRunParams,
    ) -> Result<CommandOutput<TrialOut>> {
        self.command("trial.variant_run", ctx, p, |tx| {
            let trial = load_trial(tx.conn, &p.trial_id)?;
            if trial.variant(p.variant).is_none() {
                return Err(not_found(format!(
                    "trial {} has no variant {}",
                    trial.trial.id, p.variant
                )));
            }
            let run_id = resolve_id(tx.conn, IdKind::Run, &p.run_id)?;
            execute(
                tx.conn,
                "UPDATE trial_variants SET run_id = ?3 WHERE trial_id = ?1 AND variant = ?2",
                &[&trial.trial.id, &p.variant, &run_id],
            )?;
            let trial = load_trial(tx.conn, &trial.trial.id)?;
            emit(tx, "trial.updated", &trial, json!({ "variant": p.variant }))?;
            Ok(TrialOut { trial })
        })
    }

    /// Update a variant's result. An ending outcome on the last running variant makes the trial
    /// done (§21.2) and writes its `trial_results`.
    pub fn trial_variant_end(
        &mut self,
        ctx: &Ctx,
        p: &VariantEndParams,
    ) -> Result<CommandOutput<TrialOut>> {
        self.command("trial.variant_end", ctx, p, |tx| {
            let trial = load_trial(tx.conn, &p.trial_id)?;
            let Some(row) = trial.variant(p.variant) else {
                return Err(not_found(format!(
                    "trial {} has no variant {}",
                    trial.trial.id, p.variant
                )));
            };
            let outcome = p.outcome.unwrap_or(row.outcome);
            let ends = !matches!(outcome, TrialOutcome::Running | TrialOutcome::Asked);
            let was_open = matches!(row.outcome, TrialOutcome::Running | TrialOutcome::Asked);
            let ended_at = if ends && was_open {
                Some(tx.now().to_owned())
            } else {
                row.ended_at.clone()
            };
            write_variant(tx.conn, &trial.trial.id, p, outcome, ended_at.as_deref())?;
            let trial = load_trial(tx.conn, &trial.trial.id)?;
            let kind = if ends && was_open {
                "trial.variant_ended"
            } else {
                "trial.updated"
            };
            emit(
                tx,
                kind,
                &trial,
                json!({ "variant": p.variant, "outcome": outcome }),
            )?;
            Ok(TrialOut {
                trial: finish_if_all_ended(tx, trial)?,
            })
        })
    }

    /// Stop a trial: open variants become `stopped`. The daemon stops their runs after this.
    pub fn trial_stop(
        &mut self,
        ctx: &Ctx,
        p: &StopTrialParams,
    ) -> Result<CommandOutput<TrialOut>> {
        self.command("trial.stop", ctx, p, |tx| {
            let trial = load_trial(tx.conn, &p.trial_id)?;
            if trial.trial.state != TrialState::Running {
                return Err(conflict(format!(
                    "trial {} is {}, not running",
                    trial.trial.id, trial.trial.state
                )));
            }
            for u in &p.usage {
                let Some(row) = trial.variant(u.variant) else {
                    return Err(not_found(format!(
                        "trial {} has no variant {}",
                        trial.trial.id, u.variant
                    )));
                };
                write_variant(
                    tx.conn,
                    &trial.trial.id,
                    u,
                    row.outcome,
                    row.ended_at.as_deref(),
                )?;
            }
            execute(
                tx.conn,
                "UPDATE trial_variants SET outcome = 'stopped', ended_at = ?2
                 WHERE trial_id = ?1 AND outcome IN ('running', 'asked')",
                &[&trial.trial.id, &tx.now()],
            )?;
            execute(
                tx.conn,
                "UPDATE trials SET state = 'stopped', ended_at = ?2 WHERE id = ?1",
                &[&trial.trial.id, &tx.now()],
            )?;
            let trial = load_trial(tx.conn, &trial.trial.id)?;
            write_results(tx, &trial)?;
            emit(tx, "trial.stopped", &trial, json!({}))?;
            Ok(TrialOut { trial })
        })
    }

    /// Choose a variant (§21.3). Allowed again on a picked trial: the person may change the pick.
    /// Moving branches and worktrees is the daemon's, after this commits.
    pub fn trial_pick(&mut self, ctx: &Ctx, p: &PickParams) -> Result<CommandOutput<TrialOut>> {
        self.command("trial.pick", ctx, p, |tx| {
            let trial = load_trial(tx.conn, &p.trial_id)?;
            if trial.trial.state == TrialState::Running {
                return Err(conflict(format!("trial {} is still running", trial.trial.id))
                    .hint("wait for it, or stop it first"));
            }
            let Some(row) = trial.variant(p.variant) else {
                return Err(not_found(format!("trial {} has no variant {}", trial.trial.id, p.variant)));
            };
            if row.run_id.is_none() {
                return Err(validation(format!("variant {} never ran", p.variant)));
            }
            if p.reason.trim().is_empty() {
                return Err(validation("say why this variant (reason)"));
            }
            execute(
                tx.conn,
                "UPDATE trials SET state = 'picked', picked_variant = ?2, pick_reason = ?3, picked_at = ?4,
                   ended_at = coalesce(ended_at, ?4)
                 WHERE id = ?1",
                &[&trial.trial.id, &p.variant, &p.reason, &tx.now()],
            )?;
            let trial = load_trial(tx.conn, &trial.trial.id)?;
            // The picked run is the task's result from here on (§21.2): its ★ run, as for a run
            // picked among several.
            let before = load_task(tx.conn, &trial.trial.task_id)?;
            let after = Task {
                picked_run_id: row.run_id.clone(),
                version: before.version + 1,
                updated_at: tx.now().to_owned(),
                ..before.clone()
            };
            write_change(tx, "task.updated", &before, &after)?;
            crate::domains::asks::follow_pick(tx, &trial.trial.id, p.variant)?;
            let effort = row.effort.as_deref().map(|e| format!(":{e}")).unwrap_or_default();
            emit(
                tx,
                "trial.picked",
                &trial,
                json!({ "variant": p.variant, "reason": p.reason }),
            )?;
            tx.emit(
                "task.logged",
                "task",
                &trial.trial.task_id,
                object(json!({
                    "kind": "note",
                    "text": format!(
                        "trial {}: picked variant {} ({}{effort}): {}",
                        trial.trial.id, p.variant, row.model, p.reason
                    ),
                })),
            )?;
            Ok(TrialOut { trial })
        })
    }
}

/// What the trials of tasks about to be deleted cost, for the tombstone the daily cap reads.
pub(crate) fn retire_trials(conn: &Connection, tasks_json: &str) -> Result<Vec<Value>> {
    query(
        conn,
        "SELECT * FROM (
           SELECT t.created_at,
             (SELECT coalesce(sum(v.cost_usd), 0) FROM trial_variants v WHERE v.trial_id = t.id)
             + (SELECT coalesce(sum(r.cost_usd), 0) FROM runs r
                WHERE r.trial_id = t.id AND r.role = 'verifier') AS usd
           FROM trials t WHERE t.task_id IN (SELECT value FROM json_each(?1))
         ) WHERE usd > 0 ORDER BY created_at",
        &[&tasks_json],
        |r| {
            Ok(json!({
                "createdAt": r.get::<_, String>(0).or_internal()?,
                "usd": r.get::<_, f64>(1).or_internal()?,
            }))
        },
    )
}

/// Replay of a `trial.*` event: overwrite the trial and its variants with the state it carries;
/// a trial that ended writes its results again.
pub(crate) fn replay(conn: &Connection, kind: &str, payload: &crate::sql::Obj) -> Result<()> {
    use crate::sql::to_columns;
    let row = payload
        .get("row")
        .and_then(Value::as_object)
        .ok_or_else(|| crate::error::internal(format!("{kind}: no row")))?;
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    execute(
        conn,
        "DELETE FROM trial_variants WHERE trial_id = ?1",
        &[&id],
    )?;
    execute(conn, "DELETE FROM trials WHERE id = ?1", &[&id])?;
    insert_row(conn, "trials", &to_columns(row, TRIAL_COLUMNS)?)?;
    for v in payload
        .get("variants")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(v) = v.as_object() {
            insert_row(conn, "trial_variants", &to_columns(v, VARIANT_COLUMNS)?)?;
        }
    }
    if matches!(kind, "trial.done" | "trial.stopped") {
        write_results_in(conn, &id)?;
    }
    Ok(())
}
