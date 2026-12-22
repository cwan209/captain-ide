//! Finishing verifications a daemon restart cut short (#245).

use super::super::in_flight::Saved;
use super::{Panel, Seen, Verify};
use crate::run_control::short_id;
use captain_core::{AskKind, AskListParams, Core, ReadEventsParams, TaskIntent, Verdict};
use captain_protocol::CaptainError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

impl Verify {
    /// Tasks an agent handed over whose check the last daemon had not saved yet when it stopped
    /// (exploratory D5, 12/22), or could not start. One that was judged since, or that somebody was
    /// asked about, waits for that instead; so does one the person set to verify.
    pub(super) fn missed_handovers(&self, pending: &HashMap<String, Saved>) -> Vec<Seen> {
        if !self.auto {
            return Vec::new();
        }
        let missed = self.store.query(|c| {
            let mut out = Vec::new();
            for n in c.task_nodes()?.into_values() {
                let t = n.task;
                if t.intent == TaskIntent::Verify
                    && t.archived_at.is_none()
                    && !pending.contains_key(&t.id)
                    && !c.trial_active_for_task(&t.id)?
                    && let Some(seq) = unanswered_handover(c, &t.id)?
                {
                    out.push(Seen::HandedOver(t.id, seq));
                }
            }
            Ok::<_, CaptainError>(out)
        });
        let missed = missed.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not look for tasks nobody is verifying");
            Vec::new()
        });
        if !missed.is_empty() {
            tracing::info!(?missed, "verifying tasks whose check never began");
        }
        missed
    }

    /// Verifications the last daemon left unfinished (#245). Its verifiers are gone: the runs
    /// reconciler marks them interrupted and does not resume them. A panel that had all answered
    /// is judged on those verdicts; anything less starts over.
    pub(super) async fn recover(self: Arc<Self>, pending: HashMap<String, Saved>) {
        for (task_id, saved) in pending {
            if let Err(err) = self.recover_one(&task_id, saved).await {
                tracing::warn!(task = task_id, error = %err, "could not finish a verification cut short by a restart");
                let id = short_id(&task_id);
                let _ = self.stuck(
                    &task_id,
                    format!(
                        "Verification of {id} was cut short by a daemon restart and could not be finished or started again ({}). Verify it again: `capi task verify {id}`.",
                        err.body.message
                    ),
                );
            }
        }
    }

    pub(super) async fn recover_one(
        self: &Arc<Self>,
        task_id: &str,
        saved: Saved,
    ) -> Result<(), CaptainError> {
        let Ok(got) = self.store.query(|c| c.task_get(task_id)) else {
            self.saved.forget(task_id);
            return Ok(());
        };
        let task = got.task.task;
        if task.archived_at.is_some()
            || matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            || self.lock().in_flight.contains_key(task_id)
        {
            self.saved.forget(task_id);
            return Ok(());
        }
        let since = saved.since.unwrap_or_else(|| self.log_head());
        if self.withdrawn(task_id, since)? {
            self.saved.forget(task_id);
            return self.note_dropped(task_id);
        }
        let worded = saved.worded.unwrap_or(since);
        if !saved.runs.is_empty() && self.reworded(task_id, worded)? {
            self.saved.forget(task_id);
            return self.check_reworded(task_id, &saved.models, since).await;
        }
        let verdicts: HashMap<String, Verdict> = self
            .store
            .query(|c| c.verdict_list(task_id))?
            .into_iter()
            .filter_map(|v| {
                let r = v.verifier_run_id.clone()?;
                saved.runs.contains(&r).then_some((r, v))
            })
            .collect();
        let answered =
            !saved.runs.is_empty() && saved.runs.iter().all(|r| verdicts.contains_key(r));
        if answered {
            let place = self.worktrees.place(task_id).await?;
            let unchanged = match &saved.before {
                Some(b) => self.worktrees.state_of(&place).await == *b,
                None => true,
            };
            if unchanged {
                tracing::info!(
                    task = task_id,
                    "judging a verification a daemon restart cut short"
                );
                let panel = Panel {
                    id: 0,
                    runs: saved.runs,
                    verdicts,
                    silent: HashSet::new(),
                    models: saved.models,
                    brief: String::new(),
                    before: saved.before.unwrap_or_default(),
                    retried: true,
                    started: Instant::now(),
                    seq: i64::MAX,
                    since,
                    worded,
                    starting: false,
                    busy: HashSet::new(),
                };
                let out = self.judged(task_id, &panel).await;
                // Changed at the last moment, it is being checked again under an entry of its own.
                if !self.is_checking(task_id) {
                    self.saved.forget(task_id);
                }
                return out;
            }
        }
        tracing::info!(
            task = task_id,
            "verifying again after a daemon restart cut it short"
        );
        self.saved.forget(task_id);
        let models = (!saved.models.is_empty()).then_some(saved.models);
        self.verify_since(task_id, None, models.as_deref(), since)
            .await
            .map(|_| ())
    }
}

/// The event that put a task in verify, if an agent or Captain did it and nothing came of it.
fn unanswered_handover(c: &Core, task_id: &str) -> Result<Option<i64>, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        since: 0,
        limit: Some(10_000),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let mut handed = None;
    for e in &events {
        let to = e.payload.get("after").and_then(|a| a.get("intent"));
        if e.kind == "task.updated" && to.is_some() {
            handed = (to.is_some_and(|i| i == "verify") && e.actor != "user").then_some(e);
        } else if e.kind == "task.verdict_recorded" {
            handed = None;
        }
    }
    let Some(handed) = handed else {
        return Ok(None);
    };
    let asks = c.ask_list(&AskListParams {
        task_id: Some(task_id.to_owned()),
        limit: Some(200),
        ..AskListParams::default()
    })?;
    // Not every card: the restart itself just made one about the worker it interrupted.
    let mut asks = asks.items.iter();
    let asked = asks.any(|a| {
        matches!(a.kind, AskKind::VerifyFail | AskKind::Stuck) && a.created_at >= handed.ts
    });
    Ok((!asked).then_some(handed.seq))
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
