//! Stopping variants: winding a run down so it reports its cost, and closing a trial.

use super::{
    Arc, Call, CaptainError, ErrorCode, Phase, RunRole, RunState, StopOptions, StopTrialParams,
    TrialFull, TrialOutcome, TrialState, Trials, Value, VariantEndParams, WIND_DOWN_POLLS, json,
    short_id,
};

use captain_core::domains::runs::UsageParams;

/// 20 s: a verifier's last words after its verdict take a few seconds.
const SETTLE_POLLS: u32 = 200;

impl Trials {
    /// A working headless run reports its cost only when its turn ends: interrupt it and give it
    /// a moment to do so, or a stopped variant would count as free against the daily cap.
    pub(super) async fn wind_down(&self, run_id: &str) {
        let working = |me: &Self| {
            me.store
                .query(|c| c.run_get(run_id))
                .is_ok_and(|g| g.run.state == RunState::Working)
        };
        if !working(self) {
            return;
        }
        match self.rt.run_control().interrupt_run(run_id).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                tracing::warn!(run_id, error = %e, "could not interrupt a trial run");
                return;
            }
        }
        for _ in 0..WIND_DOWN_POLLS {
            if !working(self) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    /// Give a working run up to `SETTLE_POLLS` × 100 ms to end its turn by itself.
    pub(super) async fn settle(&self, run_id: &str) {
        for _ in 0..SETTLE_POLLS {
            let working = self
                .store
                .query(|c| c.run_get(run_id))
                .is_ok_and(|g| g.run.state == RunState::Working);
            if !working {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    pub(crate) fn is_closing(&self, trial_id: &str) -> bool {
        self.lock().closing.contains(trial_id)
    }

    /// A run takes seconds to start, and nobody knew of it until then: the trial stopped in that
    /// time, and its agent stayed for good (exploratory C26, 12/23).
    pub(crate) async fn started_too_late(&self, trial_id: &str, run_id: &str) -> bool {
        let late = self.is_closing(trial_id);
        if late {
            self.stop_quietly(run_id).await;
        }
        late
    }

    pub(super) async fn stop_quietly(&self, run_id: &str) {
        let live = self
            .store
            .query(|c| c.run_get(run_id))
            .is_ok_and(|g| g.run.state.is_live());
        if !live {
            return;
        }
        if let Err(e) = self
            .rt
            .run_control()
            .stop_run(
                run_id,
                StopOptions {
                    force: false,
                    finished: true,
                },
            )
            .await
        {
            tracing::warn!(run_id, error = %e, "could not stop a trial run");
        }
    }

    /// Runs of the variant that never said what they cost, its verifier too: an estimate goes on
    /// the run, so the trial, the daily cap and the task all count it. A bill that still comes
    /// replaces it.
    pub(super) fn estimate_unbilled(&self, full: &TrialFull, variant: i64) {
        let Some(report) = self.report.get() else {
            return;
        };
        let mut runs = self.runs_of(full, variant, RunRole::Worker);
        runs.extend(self.runs_of(full, variant, RunRole::Verifier));
        for (i, run) in runs.iter().enumerate() {
            if run.cost_usd.is_some() {
                continue;
            }
            let Some(usd) = report.unbilled(run) else {
                continue;
            };
            // A resumed session's log starts with the earlier run's.
            let same = runs[..i]
                .iter()
                .filter(|r| r.session_ref == run.session_ref);
            let earlier: f64 = same.filter_map(|r| self.cost_now(&r.id)).sum();
            let usd = (usd - earlier).max(0.0);
            let p = UsageParams {
                id: run.id.clone(),
                cost_usd: Some(Some(usd)),
                cost_is_estimate: Some(true),
                ..UsageParams::default()
            };
            if let Err(e) = self
                .store
                .command_as("system", |c, ctx| c.run_usage(ctx, &p))
            {
                tracing::warn!(run = run.id, error = %e, "could not note what a cut run spent");
            }
        }
    }

    fn cost_now(&self, run_id: &str) -> Option<f64> {
        self.store.query(|c| c.run_get(run_id)).ok()?.run.cost_usd
    }

    // ---- trial.stop ----------------------------------------------------------------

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
    pub(super) async fn close_all(&self, full: &TrialFull) -> Vec<VariantEndParams> {
        self.lock().closing.insert(full.trial.id.clone());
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
            self.forget_saved(&full.trial.id, row.variant);
        }
        out
    }
}
