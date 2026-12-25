//! The budget of a variant whose agent keeps none of its own: Claude stops at `--max-budget-usd`,
//! Codex knows no such limit, so the daemon counts after each answer of the model.

use captain_adapters::pick::runs_headless;
use captain_core::{Run, RunRole};

use super::cost_of;
use crate::domains::trials::{Phase, Trials, budget};

/// Claude is left to its own limit: it ends its turn properly there.
fn counts_as_spent(model: &str, spent: Option<f64>, cap: f64) -> bool {
    !runs_headless(model) && spent.is_some_and(|c| c >= cap)
}

impl Trials {
    /// Whether the worker of a variant has to be stopped for what it spent; marked as such.
    pub(super) fn has_spent_its_share(&self, run: &Run) -> bool {
        if run.cost_usd.is_none() || runs_headless(&run.model) {
            return false;
        }
        let Some(key) = self.lock().by_run.get(&run.id).cloned() else {
            return false;
        };
        let Ok(full) = self.store.query(|c| c.trial_get(&key.0)) else {
            return false;
        };
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        let spent = cost_of(&self.runs_of(&full, key.1, RunRole::Worker));
        if !counts_as_spent(&run.model, spent, cap) {
            return false;
        }
        let mut st = self.lock();
        let live = st.variants.get_mut(&key);
        live.is_some_and(|l| {
            let works = matches!(&l.phase, Phase::Working { run: w } if *w == run.id);
            l.budget_hit |= works;
            works
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_codex_is_stopped_by_the_daemons_count() {
        assert!(counts_as_spent("codex", Some(0.5), 0.5));
        assert!(counts_as_spent("gpt-6.2-sol", Some(0.7), 0.5));
        assert!(!counts_as_spent("codex", Some(0.49), 0.5));
        assert!(!counts_as_spent("codex", None, 0.5));
        assert!(!counts_as_spent("sonnet", Some(0.7), 0.5));
    }
}
