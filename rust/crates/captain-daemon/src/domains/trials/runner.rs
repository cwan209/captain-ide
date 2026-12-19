//! Following each variant to its end (§21.2): its worker's turn ends (or its budget or the person
//! stops it), its outcome is classified, a finished variant goes through the verify commands and
//! then the trial's one verifier model in its own worktree, and the numbers are recorded. When
//! every variant has ended the core marks the trial done and writes `trial_results`.

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::runs::RunTrial;
use captain_core::domains::trials::{
    StopTrialParams, TrialFull, TrialListParams, TrialVariantRow, VariantEndParams,
};
use captain_core::{
    AskListParams, AskState, Run, RunRole, RunState, Verdict, VerdictResult, VerdictStage,
};
use captain_core::{TrialCommands, TrialOutcome, TrialState};
use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use serde_json::{Value, json};

use super::budget;
use super::{ListParams, Live, Phase, Trials, not_found};
use crate::clock::ms_from_iso;
use crate::domain::Call;
use crate::domains::git::worktrees::TaskPlace;
use crate::domains::verify::service::worker_jail;
use crate::domains::verify::service::{RecordParams, verifier_policy};
use crate::domains::verify::shell::shell_command;
use crate::domains::workspace_config;
use crate::run_control::{StartRunRequest, StopOptions, short_id};

/// A verifier's answer for one variant.
#[derive(Debug, Clone, PartialEq)]
pub struct Judged {
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub summary: String,
}

/// A variant's spend this close to its cap counts as stopped by it: Claude checks the cap between
/// steps, so a stopped run's last report can sit a little under it.
const OVER_BUDGET_SHARE: f64 = 0.98;

/// How long a stopped variant gets to report its cost: 10 s in 100 ms steps.
const WIND_DOWN_POLLS: u32 = 100;

/// How a variant's work ended, from what was seen of its worker.
#[must_use]
pub fn classify(state: RunState, budget_hit: bool, cost: Option<f64>, cap: f64) -> TrialOutcome {
    if budget_hit || cost.is_some_and(|c| c >= cap * OVER_BUDGET_SHARE) {
        TrialOutcome::OverBudget
    } else if state == RunState::Idle {
        TrialOutcome::Finished
    } else {
        TrialOutcome::Failed
    }
}

fn seconds_between(start: Option<&str>, end: Option<&str>) -> Option<f64> {
    let s = ms_from_iso(start?)?;
    let e = ms_from_iso(end?)?;
    #[allow(clippy::cast_precision_loss)]
    Some(((e - s).max(0) as f64 / 1000.0).round())
}

impl Trials {
    fn trial(&self, r: &str) -> Result<TrialFull, CaptainError> {
        self.store.query(|c| c.trial_get(r))
    }

    fn row(full: &TrialFull, k: i64) -> Result<&TrialVariantRow, CaptainError> {
        full.variants
            .iter()
            .find(|v| v.variant == k)
            .ok_or_else(|| not_found(format!("trial {} has no variant {k}", full.trial.id)))
    }

    /// Asks the run created that nobody has answered yet.
    fn open_asks_of(&self, run: &Run) -> usize {
        self.asks_of(run)
            .iter()
            .filter(|a| a.state == AskState::Open)
            .count()
    }

    fn asks_of(&self, run: &Run) -> Vec<captain_core::Ask> {
        let Some(task_id) = &run.task_id else {
            return Vec::new();
        };
        self.store
            .query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(task_id.clone()),
                    limit: Some(200),
                    ..AskListParams::default()
                })
            })
            .map(|p| {
                p.items
                    .into_iter()
                    .filter(|a| a.run_id.as_deref() == Some(run.id.as_str()))
                    .collect()
            })
            .unwrap_or_default()
    }

    // ---- following runs ----------------------------------------------------------------------

    pub(crate) fn on_run_changed(self: &Arc<Self>, run: &Run) {
        let ended = run.state == RunState::Idle || run.state.is_terminal();
        if !ended {
            // The person answered a variant's question: it works again.
            if run.state == RunState::Working && self.set_asked(&run.id, false) {
                self.mark(&run.id, TrialOutcome::Running);
            }
            return;
        }
        let phase = {
            let st = self.lock();
            let Some(key) = st.by_run.get(&run.id) else {
                return;
            };
            st.variants.get(key).map(|l| l.phase.clone())
        };
        match phase {
            Some(Phase::Working { run: w }) if w == run.id => {
                // A headless worker that asked waits idle for the answer; the answer starts its
                // next turn. Only its process ending (or a stop) ends the variant then.
                if run.state == RunState::Idle && self.open_asks_of(run) > 0 {
                    if self.set_asked(&run.id, true) {
                        self.mark(&run.id, TrialOutcome::Asked);
                    }
                    return;
                }
                self.work_ended(&run.id);
            }
            Some(Phase::Judging {
                verifier, verdict, ..
            }) if verifier == run.id && verdict.is_none() => {
                self.judged(&run.id);
            }
            _ => {}
        }
    }

    /// Flip a live variant's waiting-on-an-ask flag; true when it changed.
    fn set_asked(&self, run_id: &str, asked: bool) -> bool {
        let mut st = self.lock();
        let Some(key) = st.by_run.get(run_id).cloned() else {
            return false;
        };
        match st.variants.get_mut(&key) {
            Some(l)
                if matches!(&l.phase, Phase::Working { run } if run == run_id)
                    && l.asked != asked =>
            {
                l.asked = asked;
                true
            }
            _ => false,
        }
    }

    /// Show a live variant as running or waiting on its question (`asked` does not end it).
    fn mark(&self, run_id: &str, outcome: TrialOutcome) {
        let Some((trial_id, variant)) = self.lock().by_run.get(run_id).cloned() else {
            return;
        };
        let p = VariantEndParams {
            trial_id,
            variant,
            outcome: Some(outcome),
            ..VariantEndParams::default()
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.trial_variant_end(ctx, &p))
        {
            tracing::warn!(run_id, error = %e, "could not update a trial variant");
        }
    }

    /// The worker's turn is over: classify, verify, record.
    pub(crate) fn work_ended(self: &Arc<Self>, run_id: &str) {
        let key = {
            let mut st = self.lock();
            let Some(key) = st.by_run.get(run_id).cloned() else {
                return;
            };
            let Some(live) = st.variants.get_mut(&key) else {
                return;
            };
            if !matches!(&live.phase, Phase::Working { run } if run == run_id) {
                return;
            }
            live.phase = Phase::Collecting {
                run: run_id.to_owned(),
            };
            key
        };
        let me = Arc::clone(self);
        let run_id = run_id.to_owned();
        tokio::spawn(async move {
            if let Err(err) = me.collect(&key.0, key.1, &run_id).await {
                tracing::error!(trial = key.0, variant = key.1, error = %err, "could not finish a trial variant");
                me.lock().variants.remove(&key);
            }
        });
    }

    async fn collect(
        self: &Arc<Self>,
        trial_id: &str,
        k: i64,
        run_id: &str,
    ) -> Result<(), CaptainError> {
        let seen = self.store.query(|c| c.run_get(run_id))?.run;
        let state_at_end = seen.state;
        self.stop_quietly(run_id).await;
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?.clone();
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let budget_hit = self
            .lock()
            .variants
            .get(&(trial_id.to_owned(), k))
            .is_some_and(|l| l.budget_hit);
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        let outcome = classify(state_at_end, budget_hit, run.cost_usd, cap);
        if outcome != TrialOutcome::Finished {
            return self
                .end_variant(trial_id, k, outcome, TrialCommands::None, None)
                .await;
        }
        let path = Path::new(&row.worktree_path);
        let repo = self.worktrees.repo_for(Some(&full.trial.task_id)).await?;
        let cfg = workspace_config::load(&self.rt.config.home);
        let commands = workspace_config::verify_commands_for(
            &cfg.verify,
            &workspace_config::workspace(&self.rt.config),
            Path::new(&repo),
        );
        let mut failed = None;
        let jail = worker_jail(&self.rt.config, &self.worktrees, path).await;
        for command in &commands {
            let r = shell_command(command, path, self.command_timeout, &jail).await;
            if !r.ok {
                failed = Some(r);
                break;
            }
        }
        if let Some(f) = failed {
            let judged = Judged {
                result: VerdictResult::Fail,
                passed: None,
                total: None,
                summary: format!("`{}` failed:\n{}", f.command, f.output),
            };
            return self
                .end_variant(trial_id, k, outcome, TrialCommands::Fail, Some(judged))
                .await;
        }
        let commands_result = if commands.is_empty() {
            TrialCommands::None
        } else {
            TrialCommands::Pass
        };
        self.start_verifier(&full, &row, run_id, commands_result, &commands)
            .await
    }

    /// The trial's one verifier model judges the variant's worktree, not told which model did it.
    async fn start_verifier(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        worker_run: &str,
        commands_result: TrialCommands,
        commands: &[String],
    ) -> Result<(), CaptainError> {
        let k = row.variant;
        let trial_id = full.trial.id.clone();
        let before = self.worktrees.state(Path::new(&row.worktree_path)).await;
        let brief = verifier_brief(&full.brief_snapshot, &full.trial.base_sha, commands);
        let mut req = StartRunRequest::new(
            &full.trial.task_id,
            RunRole::Verifier,
            brief,
            full.trial.verifier_model.clone(),
        );
        req.cwd = Some(row.worktree_path.clone());
        req.policy = Some(verifier_policy());
        req.trial = Some(RunTrial {
            trial_id: trial_id.clone(),
            variant: k,
        });
        match self.rt.run_control().start_run(req, "system").await {
            Ok(v) => {
                {
                    let mut st = self.lock();
                    st.by_run.insert(v.id.clone(), (trial_id.clone(), k));
                    if let Some(live) = st.variants.get_mut(&(trial_id.clone(), k)) {
                        live.phase = Phase::Judging {
                            run: worker_run.to_owned(),
                            verifier: v.id.clone(),
                            commands: commands_result,
                            before,
                            verdict: None,
                        };
                    }
                }
                if let Ok(now) = self.store.query(|c| c.run_get(&v.id)).map(|g| g.run) {
                    self.on_run_changed(&now);
                }
                Ok(())
            }
            Err(e) => {
                let judged = Judged {
                    result: VerdictResult::Fail,
                    passed: None,
                    total: None,
                    summary: format!("the verifier could not start: {e}"),
                };
                // No verdict is not a failing verdict: keep the result empty, the reason in it.
                self.end_variant_with(
                    &trial_id,
                    k,
                    TrialOutcome::Finished,
                    commands_result,
                    None,
                    Some(judged.summary),
                )
                .await
            }
        }
    }

    /// verdict.record from a trial's verifier: the verdict is the variant's, never the task's.
    /// `None` when the run is not a trial verifier (the verify domain handles it).
    pub fn record_verdict(
        &self,
        run: &Run,
        p: &RecordParams,
    ) -> Option<Result<Verdict, CaptainError>> {
        run.trial_id.as_ref()?;
        let key = self.lock().by_run.get(&run.id).cloned();
        let judged = Judged {
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
        };
        let accepted = key.is_some_and(|key| {
            let mut st = self.lock();
            match st.variants.get_mut(&key).map(|l| &mut l.phase) {
                Some(Phase::Judging {
                    verifier, verdict, ..
                }) if *verifier == run.id && verdict.is_none() => {
                    *verdict = Some(judged);
                    true
                }
                _ => false,
            }
        });
        if !accepted {
            return Some(Err(CaptainError::new(
                ErrorCode::Conflict,
                "this trial variant already has a verdict",
            )
            .with_hint("record one verdict per verification")));
        }
        Some(Ok(Verdict {
            id: Id::new(IdKind::Verdict).as_str().to_owned(),
            task_id: run.task_id.clone().unwrap_or_default(),
            run_id: None,
            verifier_run_id: Some(run.id.clone()),
            stage: VerdictStage::Verifier,
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
            created_at: self.rt.clock.now_iso(),
        }))
    }

    /// Call after `record_verdict` accepted one: the verifier is done.
    pub fn after_verdict(self: &Arc<Self>, run_id: &str) {
        self.judged(run_id);
    }

    /// The verifier answered or went quiet: check it left the worktree alone, then record.
    fn judged(self: &Arc<Self>, verifier_run: &str) {
        let taken = {
            let mut st = self.lock();
            let Some(key) = st.by_run.get(verifier_run).cloned() else {
                return;
            };
            let Some(live) = st.variants.get_mut(&key) else {
                return;
            };
            match std::mem::replace(
                &mut live.phase,
                Phase::Collecting {
                    run: verifier_run.to_owned(),
                },
            ) {
                Phase::Judging {
                    verifier,
                    commands,
                    before,
                    verdict,
                    ..
                } if verifier == verifier_run => Some((key, commands, before, verdict)),
                other => {
                    live.phase = other;
                    None
                }
            }
        };
        let Some(((trial_id, k), commands, before, verdict)) = taken else {
            return;
        };
        let me = Arc::clone(self);
        let verifier_run = verifier_run.to_owned();
        tokio::spawn(async move {
            me.stop_quietly(&verifier_run).await;
            let res = async {
                let full = me.trial(&trial_id)?;
                let row = Self::row(&full, k)?.clone();
                let path = Path::new(&row.worktree_path);
                if me.worktrees.state(path).await != before {
                    let place = TaskPlace::Git {
                        path: row.worktree_path.clone(),
                        branch: row.branch.clone(),
                        base_sha: full.trial.base_sha.clone(),
                        repo: String::new(),
                    };
                    let restored = me.worktrees.restore(&place, &before).await;
                    tracing::warn!(
                        trial = trial_id,
                        variant = k,
                        restored,
                        "a trial verifier changed the variant's worktree; its verdict is void"
                    );
                    return me
                        .end_variant_with(
                            &trial_id,
                            k,
                            TrialOutcome::Finished,
                            commands,
                            None,
                            Some(
                                "the verifier changed the worktree; its verdict was thrown away"
                                    .into(),
                            ),
                        )
                        .await;
                }
                match verdict {
                    Some(v) => {
                        me.end_variant(&trial_id, k, TrialOutcome::Finished, commands, Some(v))
                            .await
                    }
                    None => {
                        me.end_variant_with(
                            &trial_id,
                            k,
                            TrialOutcome::Finished,
                            commands,
                            None,
                            Some("the verifier ended without a verdict".into()),
                        )
                        .await
                    }
                }
            }
            .await;
            if let Err(err) = res {
                tracing::error!(trial = trial_id, variant = k, error = %err, "could not record a trial variant");
                me.lock().variants.remove(&(trial_id, k));
            }
        });
    }

    async fn end_variant(
        &self,
        trial_id: &str,
        k: i64,
        outcome: TrialOutcome,
        commands: TrialCommands,
        judged: Option<Judged>,
    ) -> Result<(), CaptainError> {
        match judged {
            Some(j) => {
                self.end_with_verdict(
                    trial_id,
                    k,
                    outcome,
                    commands,
                    Some(j.result),
                    j.passed,
                    j.total,
                    Some(j.summary),
                )
                .await
            }
            None => {
                self.end_with_verdict(trial_id, k, outcome, commands, None, None, None, None)
                    .await
            }
        }
    }

    async fn end_variant_with(
        &self,
        trial_id: &str,
        k: i64,
        outcome: TrialOutcome,
        commands: TrialCommands,
        verdict: Option<VerdictResult>,
        summary: Option<String>,
    ) -> Result<(), CaptainError> {
        self.end_with_verdict(trial_id, k, outcome, commands, verdict, None, None, summary)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn end_with_verdict(
        &self,
        trial_id: &str,
        k: i64,
        outcome: TrialOutcome,
        commands: TrialCommands,
        verdict: Option<VerdictResult>,
        passed: Option<i64>,
        total: Option<i64>,
        summary: Option<String>,
    ) -> Result<(), CaptainError> {
        let live = self.forget(trial_id, k);
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?.clone();
        let mut p = self.usage(&full, &row, live.as_ref()).await;
        p.outcome = Some(outcome);
        p.commands = Some(commands);
        p.verdict = verdict;
        p.passed = passed;
        p.total = total;
        p.verdict_summary = summary;
        self.store
            .command_as("system", |c, ctx| c.trial_variant_end(ctx, &p))?;
        tracing::info!(
            trial = trial_id,
            variant = k,
            %outcome,
            "trial variant ended"
        );
        Ok(())
    }

    /// A variant whose worker never started: failed, nothing spent.
    pub(crate) async fn end_unstarted(&self, trial_id: &str, k: i64, why: &str) {
        let res = self
            .end_variant_with(
                trial_id,
                k,
                TrialOutcome::Failed,
                TrialCommands::None,
                None,
                Some(format!("the worker could not start: {why}")),
            )
            .await;
        if let Err(e) = res {
            tracing::error!(trial_id, variant = k, error = %e, "could not record a variant that failed to start");
        }
    }

    /// Drop a variant from what the daemon follows; what it knew of it.
    fn forget(&self, trial_id: &str, k: i64) -> Option<Live> {
        let mut st = self.lock();
        let live = st.variants.remove(&(trial_id.to_owned(), k));
        st.by_run.retain(|_, v| !(v.0 == trial_id && v.1 == k));
        live
    }

    /// Cost, time, turns, asks and diff size of a variant's worker run.
    async fn usage(
        &self,
        full: &TrialFull,
        row: &TrialVariantRow,
        live: Option<&Live>,
    ) -> VariantEndParams {
        let run = row
            .run_id
            .as_ref()
            .and_then(|r| self.store.query(|c| c.run_get(r)).ok())
            .map(|g| g.run);
        let (files, insertions, deletions) = if Path::new(&row.worktree_path).exists() {
            self.worktrees
                .diff_size(Path::new(&row.worktree_path), &full.trial.base_sha)
                .await
        } else {
            (0, 0, 0)
        };
        let tool_calls = live.map_or(0, |l| l.tool_calls);
        VariantEndParams {
            trial_id: full.trial.id.clone(),
            variant: row.variant,
            cost_usd: run.as_ref().and_then(|r| r.cost_usd),
            duration_sec: run.as_ref().and_then(|r| {
                seconds_between(
                    r.started_at.as_deref(),
                    r.ended_at.as_deref().or(Some(&self.rt.clock.now_iso())),
                )
            }),
            // Claude's own count is one model call per tool call, plus the final answer.
            turns: run.as_ref().map(|_| tool_calls + 1),
            asks: run
                .as_ref()
                .map(|r| i64::try_from(self.asks_of(r).len()).unwrap_or(0)),
            diff_files: Some(files),
            diff_insertions: Some(insertions),
            diff_deletions: Some(deletions),
            ..VariantEndParams::default()
        }
    }

    /// A working headless run reports its cost only when its turn ends: interrupt it and give it
    /// a moment to do so, or a stopped variant would count as free against the daily cap.
    async fn wind_down(&self, run_id: &str) {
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

    async fn stop_quietly(&self, run_id: &str) {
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

/// The verifier's brief: the frozen task, how to look at the change, how to report. It never says
/// which model did the work (§21.2).
#[must_use]
pub fn verifier_brief(snapshot: &str, base_sha: &str, commands: &[String]) -> String {
    let ran = if commands.is_empty() {
        "- No verify commands are configured for this repository.".to_owned()
    } else {
        format!(
            "- These already passed here: {}.",
            commands
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    [
        "# Verify a trial result".to_owned(),
        "An agent did this task in this directory (a git worktree). Judge whether the work meets every acceptance criterion. Do not change any file.".to_owned(),
        format!("## The task as the agent got it\n\n{snapshot}"),
        format!("## How to check\n- What changed: `git status`, `git log --oneline {base_sha}..HEAD`, `git diff {base_sha}` (includes uncommitted work).\n{ran}"),
        "## Report\n\nCount the acceptance criteria: only the items the task lists as its acceptance criteria. The rest of the brief is context. For each, decide from what you read whether it holds. Then run exactly once:\n\n`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary \"<one line per criterion that does not hold, with why; or: all N criteria hold>\"`\n\npass = every criterion holds; partial = some do; fail = none do, or the work is missing. Judge only what the criteria say. You may run the code to check it; do not change, create or commit any file in this directory: a verifier that changed it has its verdict thrown away. Always record a verdict before you stop.".to_owned(),
    ]
    .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcome_from_what_was_seen() {
        use TrialOutcome::{Failed, Finished, OverBudget};
        assert_eq!(classify(RunState::Idle, false, Some(0.5), 2.0), Finished);
        assert_eq!(classify(RunState::Idle, true, Some(0.5), 2.0), OverBudget);
        assert_eq!(classify(RunState::Idle, false, Some(1.99), 2.0), OverBudget);
        assert_eq!(classify(RunState::Killed, false, None, 2.0), Failed);
        assert_eq!(classify(RunState::Errored, false, Some(0.1), 2.0), Failed);
    }

    #[test]
    fn verifier_brief_names_no_model() {
        let b = verifier_brief(
            "# Add login\n\n## Done when\n\n- a form",
            "abc123",
            &["pnpm test".into()],
        );
        assert!(b.contains("git diff abc123"));
        assert!(b.contains("`pnpm test`"));
        for m in ["opus", "sonnet", "haiku", "model"] {
            assert!(!b.to_lowercase().contains(m), "{m}");
        }
    }
}
