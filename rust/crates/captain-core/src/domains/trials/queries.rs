//! Reading trials, and what they cost.

use captain_protocol::IdKind;

use super::{
    TrialFull, TrialListParams, TrialResultRow, TrialResultsParams, load_trial, select_trials,
};
use crate::domains::runs::RunTrial;
use crate::error::OrInternal;
use crate::model::{Size, TrialState};
use crate::sql::{query, resolve_id, scalar, select, select_one};
use crate::{Core, Result};

impl Core {
    pub fn trial_get(&self, r: &str) -> Result<TrialFull> {
        load_trial(&self.conn, r)
    }

    /// Newest first.
    pub fn trial_list(&self, p: &TrialListParams) -> Result<Vec<TrialFull>> {
        let task = p
            .task_id
            .as_deref()
            .map(|r| resolve_id(&self.conn, IdKind::Task, r))
            .transpose()?;
        let state = p.state.map(TrialState::as_str);
        select_trials(
            &self.conn,
            "WHERE (?1 IS NULL OR task_id = ?1) AND (?2 IS NULL OR state = ?2) ORDER BY id DESC",
            &[&task, &state],
        )
    }

    pub fn trials_of_task(&self, task_id: &str) -> Result<Vec<TrialFull>> {
        select_trials(
            &self.conn,
            "WHERE task_id = ?1 ORDER BY id DESC",
            &[&task_id],
        )
    }

    /// A trial still owns the task (running, or done with nothing picked from it or from a later
    /// one): the scheduler starts no ordinary worker on it.
    pub fn trial_active_for_task(&self, task_id: &str) -> Result<bool> {
        Ok(!scalar(
            &self.conn,
            "SELECT 1 FROM trials t WHERE task_id = ?1 AND (state = 'running' OR (state = 'done'
               AND NOT EXISTS (SELECT 1 FROM trials l
                               WHERE l.task_id = t.task_id AND l.state = 'picked' AND l.id > t.id)))
             LIMIT 1",
            &[&task_id],
        )?
        .is_null())
    }

    /// Which trial variant a run is, if any.
    pub fn trial_of_run(&self, run_id: &str) -> Result<Option<RunTrial>> {
        select_one(
            &self.conn,
            "SELECT trial_id, variant FROM runs WHERE id = ?1 AND trial_id IS NOT NULL",
            &[&run_id],
        )
    }

    /// Newest first.
    pub fn trial_results(&self, p: &TrialResultsParams) -> Result<Vec<TrialResultRow>> {
        let size = p.size.map(Size::as_str);
        select(
            &self.conn,
            "SELECT trial_id, variant, task_id, model, effort, size, outcome, verdict, passed, total,
               cost_usd, duration_sec, created_at
             FROM trial_results
             WHERE (?1 IS NULL OR created_at >= ?1) AND (?2 IS NULL OR size = ?2) AND (?3 IS NULL OR model = ?3)
             ORDER BY created_at DESC, trial_id DESC, variant",
            &[&p.since, &size, &p.model],
        )
    }

    /// What trials created at or after `since` have cost, their verifiers too: the daily cap (§21.4).
    /// Deleting a task does not refund its trials (exploratory P28): their tombstones count too.
    pub fn trial_spent_since(&self, since: &str) -> Result<f64> {
        let v = scalar(
            &self.conn,
            "SELECT (SELECT coalesce(sum(v.cost_usd), 0) FROM trial_variants v
                     JOIN trials t ON t.id = v.trial_id WHERE t.created_at >= ?1)
                  + (SELECT coalesce(sum(r.cost_usd), 0) FROM runs r
                     JOIN trials t ON t.id = r.trial_id
                     WHERE r.role = 'verifier' AND t.created_at >= ?1)
                  + (SELECT coalesce(sum(json_extract(c.value, '$.usd')), 0)
                     FROM events e, json_each(e.payload, '$.retiredTrials') c
                     WHERE e.type = 'task.deleted'
                       AND json_extract(c.value, '$.createdAt') >= ?1)",
            &[&since],
        )?;
        Ok(v.as_f64().unwrap_or(0.0))
    }

    /// What a trial's verifier runs cost: part of its spend, though no variant's.
    pub fn trial_verifier_cost(&self, trial_id: &str) -> Result<f64> {
        let v = scalar(
            &self.conn,
            "SELECT coalesce(sum(cost_usd), 0) FROM runs WHERE trial_id = ?1 AND role = 'verifier'",
            &[&trial_id],
        )?;
        Ok(v.as_f64().unwrap_or(0.0))
    }

    /// Mean cost of one finished variant on tasks of this size, and how many it averages:
    /// the `--dry-run` estimate (§21.3). `None` size averages every size.
    pub fn trial_avg_cost(&self, size: Option<Size>) -> Result<(Option<f64>, i64)> {
        self.trial_avg_cost_for(None, None, size)
    }

    /// Mean cost of finished variants that match every given filter (`None` = any): a haiku
    /// variant priced from opus runs would be off by an order of magnitude.
    pub fn trial_avg_cost_for(
        &self,
        model: Option<&str>,
        effort: Option<&str>,
        size: Option<Size>,
    ) -> Result<(Option<f64>, i64)> {
        let size = size.map(Size::as_str);
        let rows = query(
            &self.conn,
            // Over-budget and failed variants spent real money too; dropped, an expensive model
            // that overran its cap would be priced from the cheaper ones that finished.
            "SELECT avg(cost_usd), count(*) FROM trial_results
             WHERE outcome IN ('finished', 'over_budget', 'failed') AND cost_usd IS NOT NULL
               AND (?1 IS NULL OR size = ?1)
               AND (?2 IS NULL OR model = ?2) AND (?3 IS NULL OR effort = ?3)",
            &[&size, &model, &effort],
            |r| {
                Ok((
                    r.get::<_, Option<f64>>(0).or_internal()?,
                    r.get::<_, i64>(1).or_internal()?,
                ))
            },
        )?;
        Ok(rows.into_iter().next().unwrap_or((None, 0)))
    }

    /// The most a variant of `model` spent on a single model call (`turns = 1`: no tool call):
    /// the prompt-cache write of a first turn, which no per-turn cap can stop.
    pub fn trial_first_turn_cost(&self, model: &str) -> Result<Option<f64>> {
        let rows = query(
            &self.conn,
            "SELECT max(cost_usd) FROM trial_variants
             WHERE model = ?1 AND turns = 1 AND cost_usd IS NOT NULL",
            &[&model],
            |r| r.get::<_, Option<f64>>(0).or_internal(),
        )?;
        Ok(rows.into_iter().next().flatten())
    }
}
