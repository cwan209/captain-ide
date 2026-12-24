//! Turning a panel's verdicts into the task's next state.

use super::answers::ACCEPT;
use super::findings::nothing_failed;
use super::{MAX_FAILED_CHECKS, Panel, Verify};
use crate::run_control::{StopOptions, short_id};
use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{
    AskKind, CreateAskParams, Run, RunRole, RunState, Task, TaskIntent, Verdict, VerdictResult,
    VerdictStage,
};
use captain_protocol::{AskReason, CaptainError};
use std::collections::HashSet;
use std::sync::Arc;

/// Criteria met, as "2/3". A verdict that failed on the goal alone may count every criterion as
/// met; "fail (3/3)" reads as a contradiction, so it has no score.
fn score_of(v: &Verdict) -> Option<String> {
    let (p, t) = (v.passed?, v.total?);
    (v.result == VerdictResult::Pass || p < t).then(|| format!("{p}/{t}"))
}

/// How the card of a failed check starts: the desktop app reads it.
#[must_use]
pub(crate) fn headline(title: &str, v: &Verdict) -> String {
    let score = score_of(v).map_or_else(String::new, |s| format!(" ({s})"));
    format!("Verification of \"{title}\" {}{score}", v.result.as_str())
}

impl Verify {
    pub(super) fn stuck(&self, task_id: &str, body: String) -> Result<(), CaptainError> {
        self.stuck_for(task_id, None, body)
    }

    /// `reason`: for a card the daemon has to find again.
    pub(super) fn stuck_for(
        &self,
        task_id: &str,
        reason: Option<AskReason>,
        body: String,
    ) -> Result<(), CaptainError> {
        let p = CreateAskParams {
            reason,
            body,
            task_id: Some(task_id.to_owned()),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }

    pub(super) async fn judged(
        self: &Arc<Self>,
        task_id: &str,
        flight: &Panel,
    ) -> Result<(), CaptainError> {
        if self.archived(task_id).await? {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let worker = self.worker_of(&task.id)?;
        let verdicts: Vec<Verdict> = flight
            .runs
            .iter()
            .filter_map(|r| flight.verdicts.get(r).cloned())
            .collect();
        if !flight.silent.is_empty() {
            let mut silent: Vec<&String> = flight.silent.iter().collect();
            silent.sort();
            let quiet = silent
                .iter()
                .map(|r| short_id(r))
                .collect::<Vec<_>>()
                .join(", ");
            let first = silent.first().map(|r| short_id(r)).unwrap_or_default();
            let others = if verdicts.is_empty() {
                String::new()
            } else {
                format!("\nThe others said:\n{}", self.panel_lines(&verdicts))
            };
            let why = flight
                .stood_still
                .as_deref()
                .map_or_else(String::new, super::progress::why);
            return self.stuck(
                task_id,
                format!(
                    "The verifier {quiet} stopped without a verdict.{why} Look at its output (`capi run log {first}`) and verify again (`capi task verify {}`).{others}",
                    short_id(task_id)
                ),
            );
        }
        let results: HashSet<VerdictResult> = verdicts.iter().map(|v| v.result).collect();
        if results.len() > 1 {
            // Cross-verify disagreed: say who judged what and leave the call to whoever answers
            // for it.
            let p = CreateAskParams {
                body: format!(
                    "Verifiers disagree on \"{}\":\n{}\nDecide: `capi task set {} --intent done --expect-version <v>`, or send it back to the worker.",
                    task.title,
                    self.panel_lines(&verdicts),
                    short_id(task_id)
                ),
                task_id: Some(task.id.clone()),
                run_id: worker.as_ref().map(|w| w.id.clone()),
                kind: Some(AskKind::VerifyFail),
                route_to: Some(self.asks.route_for(&task.id)?),
                options: vec![ACCEPT.into()],
                ..CreateAskParams::default()
            };
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
            return Ok(());
        }
        let Some(first) = verdicts.first() else {
            return Ok(());
        };
        if first.result != VerdictResult::Pass {
            // Agreeing on a non-pass: report the lowest score, and every verifier's reasons.
            let lowest = verdicts.iter().fold(first, |a, b| {
                if b.passed.unwrap_or(0) < a.passed.unwrap_or(0) {
                    b
                } else {
                    a
                }
            });
            let combined = if verdicts.len() == 1 {
                lowest.clone()
            } else {
                Verdict {
                    summary: self.panel_lines(&verdicts),
                    ..lowest.clone()
                }
            };
            return self.failed(&task, &combined, worker.as_ref()).await;
        }
        if !self.pass(&task.id, flight.since, flight.worded)? {
            self.check_reworded(&task.id, &flight.models, flight.since)
                .await?;
        }
        Ok(())
    }

    pub(super) fn set_intent(&self, task: &Task, intent: TaskIntent) -> Result<(), CaptainError> {
        let p = UpdateParams {
            id: task.id.clone(),
            expect_version: task.version,
            patch: TaskPatch {
                intent: Some(intent),
                ..TaskPatch::default()
            },
        };
        // Its worker is stopped by the finished-tasks job, as for a task finished any other way.
        self.store
            .command_as("system", |c, ctx| c.task_update(ctx, &p))?;
        Ok(())
    }

    /// One line per verifier: its model, result, score and summary.
    pub(super) fn panel_lines(&self, verdicts: &[Verdict]) -> String {
        verdicts
            .iter()
            .map(|v| {
                let model = v
                    .verifier_run_id
                    .as_ref()
                    .and_then(|r| self.store.query(|c| c.run_get(r)).ok())
                    .map_or_else(|| "?".to_owned(), |r| r.run.model);
                let score = score_of(v).map_or_else(String::new, |s| format!(" {s}"));
                format!("- {model}: {}{score}: {}", v.result.as_str(), v.summary)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) async fn failed(
        &self,
        task: &Task,
        verdict: &Verdict,
        worker: Option<&Run>,
    ) -> Result<(), CaptainError> {
        if self.broke(task, verdict)? {
            return Ok(());
        }
        let head = headline(&task.title, verdict);
        // A tree whose fixes don't converge (each check finds something new, the leader adds a
        // draft, round after round: Mac mini 12/17) goes to the person after a few rounds.
        let past = self.store.query(|c| c.verdict_list(&task.id))?;
        let rounds = past
            .iter()
            .filter(|v| v.stage == VerdictStage::Verifier && v.result != VerdictResult::Pass)
            .count()
            .max(same_command_failed(&past));
        let too_many = rounds >= MAX_FAILED_CHECKS;
        // Nothing for the worker to fix when criteria only could not be checked: whoever has the ask
        // decides, and a worker told to "fix this" would hand the same work over again. Nor once the
        // failures went to the person: the next handover took their card away before they could
        // answer it, six times in three minutes (Mac mini 12/22). Their answer reaches the worker.
        let fixer = worker.filter(|w| w.state.is_live() && !too_many && !nothing_failed(verdict));
        let route_to = if too_many {
            "user".into()
        } else {
            self.asks.route_for(&task.id)?
        };
        let p = CreateAskParams {
            body: if too_many {
                format!(
                    "{head} (failed check {rounds}; fixes are not converging, so this comes to you):\n{}",
                    verdict.summary
                )
            } else {
                format!("{head}:\n{}", verdict.summary)
            },
            task_id: Some(task.id.clone()),
            run_id: worker.map(|w| w.id.clone()),
            kind: Some(AskKind::VerifyFail),
            route_to: Some(route_to),
            options: vec![ACCEPT.into()],
            ..CreateAskParams::default()
        };
        // Its worker mends it, and the person need not hear: a red card for the 10 seconds until the
        // next handover asked for nothing (real Claude, 12/23, three in a day). The task's page has
        // the result. Should the worker stop without handing over, `scheduler/worker_handover.rs`
        // files the card; without that, or when the check has failed too often, it comes now.
        let quiet = fixer.is_some()
            && p.route_to.as_deref() == Some("user")
            && self.rt.config.flag("CAPTAIN_WORKER_HANDOVER");
        let file = || {
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        };
        if !quiet {
            file()?;
        }
        // Back to work: the worker fixes it and hands it over again, which verifies again. A done
        // task that a person checks again (TUI `t`) and that no longer holds reopens too: left
        // done, the failed check reached nobody who would act on it (Mac mini 12/17).
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if matches!(
            now.intent,
            TaskIntent::Verify | TaskIntent::Done | TaskIntent::Blocked
        ) {
            self.set_intent(&now, TaskIntent::Todo)?;
        }
        if let Some(w) = fixer {
            let text = format!(
                "[capi] {head}:\n{}\n\nFix this, then set the task to verify again.",
                verdict.summary
            );
            if let Err(err) = self
                .rt
                .run_control()
                .send_to_run(&w.id, &text, Origin::System)
                .await
            {
                tracing::warn!(run = w.id, error = %err, "could not tell the worker");
                if quiet {
                    file()?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn stop_quietly(&self, run_id: &str) {
        match self.store.query(|c| c.run_get(run_id)) {
            // A judging leader leads on; only verifier sessions end with their verdict.
            Ok(r) if r.run.state.is_live() && r.run.role == RunRole::Verifier => {
                self.wind_down(run_id).await;
                let opts = StopOptions {
                    finished: true,
                    ..StopOptions::default()
                };
                if let Err(err) = self.rt.run_control().stop_run(run_id, opts).await {
                    tracing::warn!(run = run_id, error = %err, "could not stop a run after verification");
                }
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(run = run_id, error = %err, "could not stop a run after verification");
            }
        }
    }

    /// The task's newest worker run.
    pub(super) fn worker_of(&self, task_id: &str) -> Result<Option<Run>, CaptainError> {
        Ok(self
            .store
            .query(|c| {
                c.run_list(&RunListParams {
                    task_id: Some(task_id.to_owned()),
                    limit: Some(50),
                    ..RunListParams::default()
                })
            })?
            .items
            .into_iter()
            .find(|r| r.role == RunRole::Worker))
    }
}

/// How often in a row, up to now, the same check command failed. No verifier starts after it, so
/// these never counted, and a worker that could not mend it handed over again without end. Another
/// command that fails is progress: lint is mended, now a test fails.
fn same_command_failed(newest_first: &[Verdict]) -> usize {
    let which = |v: &Verdict| {
        let failed = v.stage == VerdictStage::Commands && v.result != VerdictResult::Pass;
        failed.then(|| v.summary.lines().next().unwrap_or_default().to_owned())
    };
    let Some(command) = newest_first.first().and_then(which) else {
        return 0;
    };
    let same = |v: &&Verdict| which(v).as_ref() == Some(&command);
    newest_first.iter().take_while(same).count()
}

/// How long a verifier may take to end its turn by itself after its verdict (usually ~1.5 s),
/// then how long an interrupted one gets to report, in 100 ms polls.
const SETTLE_POLLS: u32 = 20;
const INTERRUPT_POLLS: u32 = 30;

impl Verify {
    fn working(&self, run_id: &str) -> bool {
        self.store
            .query(|c| c.run_get(run_id))
            .is_ok_and(|g| g.run.state == RunState::Working)
    }

    /// A headless verifier reports its cost only in the result that ends its turn; a stop that
    /// closes stdin and SIGTERMs it 5 s later loses that cost for good (Mac mini 12/22: a verifier
    /// still writing after its verdict was killed and its run stayed at no cost). Let it end the
    /// turn, else interrupt it, which ends the turn with the cost, as trials do.
    async fn wind_down(&self, run_id: &str) {
        for _ in 0..SETTLE_POLLS {
            if !self.working(run_id) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        match self.rt.run_control().interrupt_run(run_id).await {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                tracing::warn!(run = run_id, error = %err, "could not interrupt a verifier");
                return;
            }
        }
        for _ in 0..INTERRUPT_POLLS {
            if !self.working(run_id) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Mac mini 12/22: a verdict that failed on the goal read "fail (3/3)".
    #[test]
    fn a_full_score_is_left_out_of_a_failed_check() {
        let score = |result: &str, passed: i64| {
            let v: Verdict = serde_json::from_value(json!({
                "id": "v", "taskId": "t", "runId": null, "verifierRunId": null, "stage": "verifier",
                "result": result, "summary": "s", "passed": passed, "total": 3, "createdAt": "a"
            }))
            .unwrap();
            score_of(&v)
        };
        assert_eq!(score("pass", 3).as_deref(), Some("3/3"));
        assert_eq!(score("partial", 2).as_deref(), Some("2/3"));
        assert_eq!(score("fail", 3), None);
    }
}
