//! Reads: the per-variant comparison, the trial list and the presets.

use super::{CaptainError, ListParams, TrialListParams, Trials, Value, budget, json};

impl Trials {
    // ---- reads ---------------------------------------------------------------------------------

    /// The §21.3 view: one row per variant, directly comparable.
    pub fn show(&self, r: &str) -> Result<Value, CaptainError> {
        let full = self.trial(r)?;
        let mut spent = 0.0;
        let mut variants = Vec::new();
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        for v in &full.variants {
            // A running variant's cost is its run's so far.
            let run = (v.cost_usd.is_none() || v.duration_sec.is_none())
                .then(|| {
                    v.run_id
                        .as_ref()
                        .and_then(|r| self.store.query(|c| c.run_get(r)).ok())
                })
                .flatten()
                .map(|g| g.run);
            let cost = v.cost_usd.or_else(|| run.as_ref().and_then(|r| r.cost_usd));
            // A worker that ended while its variant is still verified has its time already: the
            // row shows the worker done before the verdict is in.
            let duration = v.duration_sec.or_else(|| {
                run.as_ref().filter(|r| r.ended_at.is_some()).and_then(|r| {
                    super::seconds_between(r.started_at.as_deref(), r.ended_at.as_deref())
                })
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
                    "summary": v.verdict_summary,
                })),
                "costUsd": cost,
                "capUsd": cap,
                // A cent of slack: Claude's figure and the cap are both rounded.
                "overCap": cost.is_some_and(|c| c > cap + 0.005),
                "durationSec": duration,
                // Still running or being verified: the count so far, as the row will record it.
                "turns": v.turns.or_else(|| {
                    self.lock()
                        .variants
                        .get(&(full.trial.id.clone(), v.variant))
                        .map(|l| l.tool_calls + 1)
                }),
                "asks": v.asks,
                "diff": v.diff_files.map(|files| json!({
                    "files": files,
                    "insertions": v.diff_insertions.unwrap_or(0),
                    "deletions": v.diff_deletions.unwrap_or(0),
                })),
                "branch": v.branch,
            }));
        }
        // The verifiers are paid from the same budget (Mac mini 12/21: $0.12 shown, ~$0.30 spent).
        spent += self
            .store
            .query(|c| c.trial_verifier_cost(&full.trial.id))
            .unwrap_or(0.0);
        Ok(json!({
            "trial": full.trial.id,
            "task": full.trial.task_id,
            "state": full.trial.state,
            "budgetUsd": full.trial.budget_usd,
            "spentUsd": budget::round_mills(spent),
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
            "spentTodayUsd": budget::round_mills(spent),
            // Same precision as spentTodayUsd, so the two add up to the daily budget.
            "remainingUsd": budget::round_mills(budget::remaining(&cfg, spent)),
        }))
    }
}
