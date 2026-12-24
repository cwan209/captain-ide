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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::budget;
use super::{ListParams, Live, Phase, Trials, not_found};
use crate::domain::Call;
use crate::domains::git::worktrees::Kept;
use crate::domains::verify::service::worker_jail;
use crate::domains::verify::service::{RecordParams, verifier_policy};
use crate::domains::verify::shell::shell_command;
use crate::domains::workspace_config;
use crate::run_control::{StartRunRequest, StopOptions, short_id};

mod again;
pub(super) mod asking;
mod brief;
pub(super) mod cancelled;
mod numbers;
pub(super) mod pause;
pub(super) mod restart;
mod stop;
pub(super) mod turn_end;
mod views;

pub(super) use numbers::cost_of;
use numbers::variant_place;

/// A verifier's answer for one variant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Judged {
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub summary: String,
}

/// Why a variant nobody looked at has no verdict. A "fail" would be the word on its model (HS117).
fn unread(why: &str) -> String {
    format!("Nothing was checked: {why}")
}

/// A variant's spend this close to its cap counts as stopped by it: Claude checks the cap between
/// steps, so a stopped run's last report can sit a little under it.
const OVER_BUDGET_SHARE: f64 = 0.98;

/// How long a stopped variant gets to report its cost: 10 s in 100 ms steps.
const WIND_DOWN_POLLS: u32 = 100;

/// Of Claude's error message, what a variant's row keeps.
pub(super) const MAX_SAID: usize = 500;

/// The verdict of a variant whose worker ended without changing anything since the trial's base.
pub const NO_CHANGES: &str =
    "the variant changed nothing: no commit or file differs from the trial's start";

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

/// Why a verdict is not taken. On a slow machine a verifier can be done before its start is: told
/// that the variant "already has a verdict", it left without one (exploratory HS111, 12/24).
fn refusal(has_seat: bool, phase: Option<&Phase>) -> CaptainError {
    let (says, hint) = if !has_seat && matches!(phase, Some(Phase::Collecting { .. })) {
        (
            "this verification is still being set up",
            "nothing was recorded: run the same command again in a few seconds",
        )
    } else {
        (
            "this trial variant already has a verdict",
            "record one verdict per verification",
        )
    };
    CaptainError::new(ErrorCode::Conflict, says).with_hint(hint)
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
        // Also what it asked before a restart cut it.
        let full = run.trial_id.as_deref().and_then(|t| self.trial(t).ok());
        let mut ids = vec![run.id.clone()];
        if let (Some(full), Some(k)) = (full, run.variant) {
            ids.extend(self.runs_of(&full, k, run.role).into_iter().map(|r| r.id));
        }
        self.store
            .query(|c| {
                c.ask_all(&AskListParams {
                    task_id: Some(task_id.clone()),
                    ..AskListParams::default()
                })
            })
            .map(|p| {
                p.into_iter()
                    .filter(|a| a.run_id.as_ref().is_some_and(|r| ids.contains(r)))
                    .collect()
            })
            .unwrap_or_default()
    }

    // ---- following runs ----------------------------------------------------------------------

    pub(crate) fn on_run_changed(self: &Arc<Self>, run: &Run) {
        // `errored` too: Claude has given up on the turn and waits at its prompt. Left running, it
        // held the whole trial (exploratory P23, 12/22). One that goes on by itself is waited for.
        let ended =
            matches!(run.state, RunState::Idle | RunState::Errored) || run.state.is_terminal();
        if !ended {
            self.follow_asks(run);
            return;
        }
        if self.is_paused(run) {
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
                    self.follow_asks(run);
                    return;
                }
                if !self.in_stop_hooks(run) {
                    self.work_ended(&run.id);
                }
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
            let mut outcome = TrialOutcome::Failed;
            let res = async {
                let ended = me.store.query(|c| c.run_get(&run_id))?.run;
                if ended.state == RunState::Idle {
                    outcome = TrialOutcome::Finished;
                }
                if restart::session_gone(&ended) {
                    return me.start_over(&key.0, key.1).await;
                }
                me.save_ended(&key.0, key.1, &run_id, ended.state);
                me.collect(&key.0, key.1, &run_id, ended.state).await
            };
            if let Err(err) = res.await {
                tracing::error!(trial = key.0, variant = key.1, error = %err, "could not finish a trial variant");
                me.not_judged(&key, outcome, TrialCommands::None, &err)
                    .await;
            }
        });
    }

    async fn collect(
        self: &Arc<Self>,
        trial_id: &str,
        k: i64,
        run_id: &str,
        state_at_end: RunState,
    ) -> Result<(), CaptainError> {
        self.stop_quietly(run_id).await;
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?.clone();
        let cost = cost_of(&self.runs_of(&full, k, RunRole::Worker));
        let (budget_hit, error) = self
            .lock()
            .variants
            .get(&(trial_id.to_owned(), k))
            .map_or((false, None), |l| (l.budget_hit, l.error.clone()));
        let cap = budget::per_variant_cap(full.trial.budget_usd, full.variants.len());
        let outcome = classify(state_at_end, budget_hit, cost, cap);
        if outcome != TrialOutcome::Finished {
            let why = error.filter(|_| outcome == TrialOutcome::Failed);
            return self
                .end_variant_with(trial_id, k, outcome, TrialCommands::None, None, why)
                .await;
        }
        let path = Path::new(&row.worktree_path);
        let (task_id, base) = (&full.trial.task_id, &full.trial.base_sha);
        let settled = self
            .worktrees
            .settle_variant(task_id, path, &row.branch, base);
        match settled.await {
            Ok(None) => {}
            // Judging it would judge what a pick does not give, and leftovers would be committed
            // to whatever branch is checked out there.
            Ok(Some(why)) => {
                return self
                    .end_variant_with(
                        trial_id,
                        k,
                        outcome,
                        TrialCommands::None,
                        None,
                        Some(unread(&why)),
                    )
                    .await;
            }
            Err(e) => {
                tracing::warn!(trial = trial_id, variant = k, error = %e, "a variant's commits may not be on its branch");
            }
        }
        if let Err(e) = self.worktrees.commit_leftovers(path).await {
            tracing::warn!(trial = trial_id, variant = k, error = %e, "could not commit a variant's leftover work");
        }
        self.worktrees.comparable(path, base).await?;
        let (files, _, _) = self.worktrees.diff_size(path, &full.trial.base_sha).await;
        if files == 0 {
            // Nothing to judge: a verifier shown a finished base would pass the empty work.
            let judged = Judged {
                result: VerdictResult::Fail,
                passed: None,
                total: None,
                summary: NO_CHANGES.to_owned(),
            };
            return self
                .end_variant(trial_id, k, outcome, TrialCommands::None, Some(judged))
                .await;
        }
        let repo = self.worktrees.repo_for(Some(&full.trial.task_id)).await?;
        let commands = match workspace_config::checks_of(&self.rt.config, Path::new(&repo)) {
            Ok(commands) => commands,
            Err(e) => {
                let why = Some(unread(&e.body.message));
                return self
                    .end_variant_with(trial_id, k, outcome, TrialCommands::None, None, why)
                    .await;
            }
        };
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
        let before = self.worktrees.state(Path::new(&row.worktree_path)).await?;
        if self.is_closing(&trial_id) {
            return Ok(());
        }
        let version = RunTrial {
            trial_id: trial_id.clone(),
            variant: k,
        };
        let brief = self.version_brief(full, &version, commands)?;
        let mut req = StartRunRequest::new(
            &full.trial.task_id,
            RunRole::Verifier,
            brief,
            full.trial.verifier_model.clone(),
        );
        req.cwd = Some(row.worktree_path.clone());
        req.policy = Some(verifier_policy());
        req.trial = Some(version);
        match self.rt.run_control().start_run(req, "system").await {
            Ok(v) => {
                if self.started_too_late(&trial_id, &v.id).await {
                    return Ok(());
                }
                self.save_judging(&trial_id, k, commands_result, &before);
                {
                    let mut st = self.lock();
                    st.by_run.insert(v.id.clone(), (trial_id.clone(), k));
                    if let Some(live) = st.variants.get_mut(&(trial_id.clone(), k)) {
                        // What the worker got over is no reason for a verifier without a verdict.
                        live.error = None;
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
        if let Err(e) = self.check_total(run, p.total) {
            return Some(Err(e));
        }
        let key = self.lock().by_run.get(&run.id).cloned();
        let judged = Judged {
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
        };
        let has_seat = key.is_some();
        let accepted = key.is_some_and(|key| {
            self.save_verdict(&key.0, key.1, &judged);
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
            let variant = run.trial_id.clone().zip(run.variant);
            let st = self.lock();
            let phase = variant.and_then(|v| st.variants.get(&v)).map(|l| &l.phase);
            return Some(Err(refusal(has_seat, phase)));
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
                } if verifier == verifier_run => {
                    Some((key, commands, before, verdict, live.error.clone()))
                }
                other => {
                    live.phase = other;
                    None
                }
            }
        };
        let Some(((trial_id, k), commands, before, verdict, error)) = taken else {
            return;
        };
        let me = Arc::clone(self);
        let verifier_run = verifier_run.to_owned();
        tokio::spawn(async move {
            // Mid-turn after its verdict: let it finish the turn and exit on its own (exit 0, cost
            // reported); one that lingers is interrupted, which still reports its cost.
            me.settle(&verifier_run).await;
            me.wind_down(&verifier_run).await;
            me.stop_quietly(&verifier_run).await;
            let res = me
                .record_judged(&trial_id, k, commands, &before, verdict, error)
                .await;
            if let Err(err) = res {
                tracing::error!(trial = trial_id, variant = k, error = %err, "could not record a trial variant");
                me.not_judged(&(trial_id, k), TrialOutcome::Finished, commands, &err)
                    .await;
            }
        });
    }

    async fn record_judged(
        self: &Arc<Self>,
        trial_id: &str,
        k: i64,
        commands: TrialCommands,
        before: &str,
        verdict: Option<Judged>,
        error: Option<String>,
    ) -> Result<(), CaptainError> {
        let full = self.trial(trial_id)?;
        let row = Self::row(&full, k)?;
        let finished = TrialOutcome::Finished;
        if self.worktrees.state(Path::new(&row.worktree_path)).await? != before {
            // The variant's diff is what the person compares, so the change must go; it may be
            // their own, so it is kept.
            let undo = self
                .worktrees
                .undo(&variant_place(&full, row), &full.trial.task_id, before)
                .await
                .unwrap_or_default();
            tracing::warn!(
                trial = trial_id,
                variant = k,
                restored = undo.done,
                "a variant's worktree changed while it was judged; its verdict is void"
            );
            let why = Some(changed_while_judged(undo.kept.as_ref()));
            return self
                .end_variant_with(trial_id, k, finished, commands, None, why)
                .await;
        }
        if verdict.is_some() {
            return self
                .end_variant(trial_id, k, finished, commands, verdict)
                .await;
        }
        if error.is_none() && self.verify_again(&full, row, commands).await? {
            return Ok(());
        }
        let why = error.map_or_else(
            || "the verifier ended without a verdict".to_owned(),
            |e| format!("the verifier ended without a verdict: {e}"),
        );
        self.end_variant_with(trial_id, k, finished, commands, None, Some(why))
            .await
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
        // What looks like an end may be the daemon's own stop; the next one takes it up again.
        if self.rt.shutdown.is_cancelled() {
            return Ok(());
        }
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
        self.forget_saved(trial_id, k);
        tracing::info!(
            trial = trial_id,
            variant = k,
            %outcome,
            "trial variant ended"
        );
        Ok(())
    }

    /// Captain could not check the variant: its repository was moved away, or the disk is full.
    /// Forgotten, it "ran" for good and held its task (exploratory HS113, 12/24).
    async fn not_judged(
        &self,
        (trial_id, k): &(String, i64),
        outcome: TrialOutcome,
        commands: TrialCommands,
        err: &CaptainError,
    ) {
        let why = Some(unread(&err.body.message));
        let ended = self
            .end_variant_with(trial_id, *k, outcome, commands, None, why)
            .await;
        if let Err(e) = ended {
            tracing::error!(trial = trial_id, variant = k, error = %e, "could not end a trial variant");
        }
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
        self.estimate_unbilled(full, row.variant);
        let runs = self.runs_of(full, row.variant, RunRole::Worker);
        let run = runs.last();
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
            cost_usd: cost_of(&runs),
            duration_sec: self.seconds_worked(&runs).map(|s| {
                (s - live.map_or(0.0, |l| l.pause.lost.as_secs_f64()))
                    .max(0.0)
                    .round()
            }),
            // Claude's own count is one model call per tool call, plus the final answer.
            turns: run.map(|_| tool_calls + 1),
            asks: run.map(|r| i64::try_from(self.asks_of(r).len()).unwrap_or(0)),
            diff_files: Some(files),
            diff_insertions: Some(insertions),
            diff_deletions: Some(deletions),
            ..VariantEndParams::default()
        }
    }
}

fn changed_while_judged(kept: Option<&Kept>) -> String {
    let kept = kept.map_or_else(String::new, |k| {
        format!("; what was undone is on branch {}", k.branch)
    });
    format!("the worktree changed while it was judged; the verdict was thrown away{kept}")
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
    fn a_verifier_without_its_seat_yet_is_told_to_try_again() {
        let being_set_up = Phase::Collecting { run: "r_1".into() };
        let hint = |e: CaptainError| e.body.hint.unwrap_or_default();
        assert!(hint(refusal(false, Some(&being_set_up))).contains("again in a few seconds"));
        for (has_seat, phase) in [(true, Some(&being_set_up)), (false, None)] {
            assert!(hint(refusal(has_seat, phase)).contains("one verdict"));
        }
    }
}
