//! trial.stop, daemon-restart recovery and the read methods (show, list, presets).

use std::sync::Arc;

use captain_core::domains::trials::{
    StopTrialParams, TrialFull, TrialListParams, VariantEndParams,
};
use captain_core::{TrialCommands, TrialOutcome, TrialState};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::budget;
use super::{ListParams, Phase, Trials};
use crate::domain::Call;
use crate::run_control::short_id;

impl Trials {
    // ---- trial.stop, recovery ----------------------------------------------------------------

    pub async fn stop_trial(self: &Arc<Self>, r: &str, call: &Call) -> Result<Value, CaptainError> {
        let full = self.trial(r)?;
        if full.trial.state != TrialState::Running {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "trial {} is {}, not running",
                    short_id(&full.trial.id),
                    full.trial.state
                ),
            ));
        }
        let ended = self.close_all(&full).await;
        let trial_id = full.trial.id.clone();
        let p = StopTrialParams {
            trial_id,
            usage: ended,
        };
        let out = self.store.command(call, |c, ctx| c.trial_stop(ctx, &p))?;
        Ok(json!({ "trial": out.trial.trial }))
    }

    /// Stop every live run of the trial and measure what each unfinished variant spent.
    async fn close_all(&self, full: &TrialFull) -> Vec<VariantEndParams> {
        let mut out = Vec::new();
        for row in full
            .variants
            .iter()
            .filter(|v| matches!(v.outcome, TrialOutcome::Running | TrialOutcome::Asked))
        {
            let live = self.forget(&full.trial.id, row.variant);
            let runs: Vec<String> = match live.as_ref().map(|l| &l.phase) {
                Some(Phase::Judging { run, verifier, .. }) => vec![run.clone(), verifier.clone()],
                Some(Phase::Working { run } | Phase::Collecting { run }) => vec![run.clone()],
                None => row.run_id.clone().into_iter().collect(),
            };
            for r in &runs {
                self.wind_down(r).await;
                self.stop_quietly(r).await;
            }
            out.push(self.usage(full, row, live.as_ref()).await);
        }
        out
    }

    /// At startup: a variant cut by the restart is not resumed (its numbers would not compare);
    /// it ends as failed, and a trial whose variants have all ended is done.
    pub(crate) async fn recover(&self) -> Result<(), CaptainError> {
        let running = self.store.query(|c| {
            c.trial_list(&TrialListParams {
                task_id: None,
                state: Some(TrialState::Running),
            })
        })?;
        for full in running {
            let t = &full.trial;
            for row in full
                .variants
                .iter()
                .filter(|v| matches!(v.outcome, TrialOutcome::Running | TrialOutcome::Asked))
            {
                if let Some(r) = &row.run_id {
                    self.stop_quietly(r).await;
                }
                self.end_variant_with(
                    &t.id,
                    row.variant,
                    TrialOutcome::Failed,
                    TrialCommands::None,
                    None,
                    Some("Captain restarted while this variant ran".into()),
                )
                .await?;
            }
        }
        Ok(())
    }

    // ---- reads ---------------------------------------------------------------------------------

    /// The §21.3 view: one row per variant, directly comparable.
    pub fn show(&self, r: &str) -> Result<Value, CaptainError> {
        let full = self.trial(r)?;
        let mut spent = 0.0;
        let mut variants = Vec::new();
        for v in &full.variants {
            // A running variant's cost is its run's so far.
            let cost = v.cost_usd.or_else(|| {
                v.run_id
                    .as_ref()
                    .and_then(|r| self.store.query(|c| c.run_get(r)).ok())
                    .and_then(|g| g.run.cost_usd)
            });
            spent += cost.unwrap_or(0.0);
            variants.push(json!({
                "variant": v.variant,
                "model": v.model,
                "effort": v.effort,
                "run": v.run_id,
                "outcome": v.outcome,
                // Nothing to show until the verify commands ran.
                "verify": v.commands.map(|c| json!({
                    "commands": c,
                    "verdict": v.verdict,
                    "passed": v.passed,
                    "total": v.total,
                })),
                "costUsd": cost,
                "durationSec": v.duration_sec,
                "turns": v.turns,
                "asks": v.asks,
                "diff": v.diff_files.map(|files| json!({
                    "files": files,
                    "insertions": v.diff_insertions.unwrap_or(0),
                    "deletions": v.diff_deletions.unwrap_or(0),
                })),
                "branch": v.branch,
            }));
        }
        Ok(json!({
            "trial": full.trial.id,
            "task": full.trial.task_id,
            "state": full.trial.state,
            "budgetUsd": full.trial.budget_usd,
            "spentUsd": budget::round_cents(spent),
            "verifier": full.trial.verifier_model,
            "variants": variants,
            "pickedVariant": full.trial.picked_variant,
            "pickReason": full.trial.pick_reason,
        }))
    }

    pub fn list(&self, p: &ListParams) -> Result<Value, CaptainError> {
        let q = TrialListParams {
            task_id: p.task_id.clone(),
            state: p.state,
        };
        let items: Vec<_> = self
            .store
            .query(|c| c.trial_list(&q))?
            .into_iter()
            .map(|f| f.trial)
            .collect();
        Ok(json!({ "items": items }))
    }

    pub fn presets(&self) -> Result<Value, CaptainError> {
        let cfg = budget::load(&self.rt.config.home);
        let since = crate::clock::iso_from_ms(self.rt.clock.now_ms() - budget::DAY_MS);
        let spent = self.store.query(|c| c.trial_spent_since(&since))?;
        Ok(json!({
            "defaultPreset": cfg.default_preset,
            // The wire needs every field: a preset's gaps are filled as trial.start would.
            "presets": cfg.presets.iter().filter_map(|(name, p)| {
                let budget = p.budget_usd?;
                Some((name.clone(), json!({
                    "variants": p.variants,
                    "verifier": p.verifier.clone().unwrap_or_else(|| self.verifier_model.clone()),
                    "budgetUsd": budget,
                })))
            }).collect::<serde_json::Map<String, Value>>(),
            "dailyBudgetUsd": cfg.daily_budget_usd,
            "agentMaxBudgetUsd": cfg.agent_max_budget_usd,
            "spentTodayUsd": budget::round_cents(spent),
            "remainingUsd": budget::round_cents(budget::remaining(&cfg, spent)),
        }))
    }
}
