//! What a variant's runs add up to. A restart may have cut its worker, so it can have several.

use captain_core::domains::runs::RunListParams;
use captain_core::domains::trials::{TrialFull, TrialVariantRow};
use captain_core::{Run, RunRole, RunState};

use crate::clock::ms_from_iso;
use crate::domains::git::worktrees::TaskPlace;
use crate::domains::trials::Trials;

/// What these runs spent together, as far as they said.
pub(in crate::domains::trials) fn cost_of(runs: &[Run]) -> Option<f64> {
    runs.iter().filter_map(|r| r.cost_usd).reduce(|a, b| a + b)
}

pub(super) fn variant_place(full: &TrialFull, row: &TrialVariantRow) -> TaskPlace {
    TaskPlace::Git {
        path: row.worktree_path.clone(),
        branch: row.branch.clone(),
        base_sha: full.trial.base_sha.clone(),
        repo: String::new(),
    }
}

impl Trials {
    /// The variant's runs of `role`, oldest first: more than one when restarts cut it.
    pub(in crate::domains::trials) fn runs_of(
        &self,
        full: &TrialFull,
        k: i64,
        role: RunRole,
    ) -> Vec<Run> {
        let p = RunListParams {
            task_id: Some(full.trial.task_id.clone()),
            limit: Some(200),
            ..RunListParams::default()
        };
        let mut runs: Vec<Run> = self
            .store
            .query(|c| c.run_list(&p))
            .inspect_err(|e| tracing::warn!(trial = full.trial.id, error = %e, "could not list a variant's runs"))
            .map(|l| l.items)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| {
                r.role == role
                    && r.variant == Some(k)
                    && r.trial_id.as_ref() == Some(&full.trial.id)
            })
            .collect();
        runs.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
        runs
    }

    /// Seconds the workers ran. The time Captain was down is not the variant's: a run cut off by
    /// that counts up to its last output.
    pub(super) fn seconds_worked(&self, runs: &[Run]) -> Option<f64> {
        let now = self.rt.clock.now_ms();
        let each = runs.iter().filter_map(|r| {
            let start = ms_from_iso(r.started_at.as_deref()?)?;
            let mut end = r.ended_at.as_deref().and_then(ms_from_iso).unwrap_or(now);
            if r.state == RunState::Interrupted
                && let Some(last) = self.last_output(&r.id)
            {
                end = end.min(last);
            }
            #[allow(clippy::cast_precision_loss)]
            Some((end - start).max(0) as f64 / 1000.0)
        });
        let each: Vec<f64> = each.collect();
        (!each.is_empty()).then(|| each.iter().sum::<f64>().round())
    }

    fn last_output(&self, run_id: &str) -> Option<i64> {
        let log = self.rt.config.runs_dir.join(run_id).join("output.log");
        let at = std::fs::metadata(log).ok()?.modified().ok()?;
        let since = at.duration_since(std::time::UNIX_EPOCH).ok()?;
        i64::try_from(since.as_millis()).ok()
    }
}
