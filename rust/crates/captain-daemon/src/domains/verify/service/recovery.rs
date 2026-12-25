//! Finishing verifications a daemon restart cut short (#245).

use super::super::in_flight::Saved;
use super::died::Died;
use super::{Panel, Seen, Verify};
use crate::domains::asks::with_fix;
use crate::domains::disk::WORKS_AGAIN;
use crate::run_control::{cut_off, short_id};
use captain_core::domains::asks::DismissParams;
use captain_core::{AskKind, AskListParams, AskState, Core, ReadEventsParams, TaskIntent, Verdict};
use captain_protocol::CaptainError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

/// What such a card says; the desktop app reads it too.
const CUT_SHORT: &str = " was cut short by a daemon restart";

impl Verify {
    /// Tasks an agent handed over whose check the last daemon had not saved yet when it stopped
    /// (exploratory D5, 12/22), or could not start, or judged without acting on it (R1). One that
    /// somebody was asked about waits for that instead; so does one the person set to verify.
    pub(super) fn missed_handovers(&self, pending: &HashMap<String, Saved>) -> Vec<Seen> {
        if !self.auto {
            return Vec::new();
        }
        let missed = self.store.query(|c| {
            let mut out = Vec::new();
            for n in c.task_nodes()?.values() {
                let t = &n.task;
                if t.intent == TaskIntent::Verify
                    && t.archived_at.is_none()
                    && !pending.contains_key(&t.id)
                    && !c.trial_active_for_task(&t.id)?
                    && let Some(seq) = unanswered_handover(c, &t.id)?
                {
                    out.push(Seen::HandedOver(t.id.clone(), seq));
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
            self.close_cut_short(&task_id);
            if let Err(err) = self.recover_one(&task_id, saved.clone()).await {
                tracing::warn!(task = task_id, error = %err, "could not finish a verification cut short by a restart");
                // The daemon's own stop is no failure: the next one goes on with it.
                if cut_off(&err) {
                    self.saved.set(&task_id, saved);
                    continue;
                }
                let id = short_id(&task_id);
                let _ = self.stuck(
                    &task_id,
                    format!(
                        "Verification of {id}{CUT_SHORT} and could not be finished or started again: {} Verify it again: `capi task verify {id}`.",
                        with_fix(&err)
                    ),
                );
                // The next start tries again: the person may have settled it by then (LD71).
                if !self.is_checking(&task_id) {
                    self.saved.set(&task_id, saved);
                }
            }
        }
    }

    /// The card of the start before, which could not check the task: it is tried again now.
    fn close_cut_short(&self, task_id: &str) {
        let p = AskListParams {
            task_id: Some(task_id.to_owned()),
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        let open = self.store.query(|c| c.ask_all(&p)).unwrap_or_default();
        for a in open {
            if a.kind == AskKind::Stuck && a.author == "system" && a.body.contains(CUT_SHORT) {
                let p = DismissParams {
                    id: a.id,
                    reason: Some("Quoll restarted and tries again".into()),
                };
                let _ = self
                    .store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p));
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
        let (runs, verdicts) = self.answers(task_id, &saved)?;
        let worded = saved.worded.unwrap_or(since);
        if !runs.is_empty() && self.reworded(task_id, worded)? {
            self.saved.forget(task_id);
            return self.check_reworded(task_id, &saved.models, since).await;
        }
        let answered = !runs.is_empty() && runs.iter().all(|r| verdicts.contains_key(r));
        if answered {
            let place = self.worktrees.place(task_id).await?;
            let unchanged = match &saved.before {
                Some(b) => self.worktrees.state_of(&place).await? == *b,
                None => true,
            };
            if unchanged {
                tracing::info!(
                    task = task_id,
                    "judging a verification a daemon restart cut short"
                );
                let before = saved.before.unwrap_or_default();
                self.worktrees.pin_judged(task_id, &before).await;
                let panel = Panel {
                    id: 0,
                    runs,
                    verdicts,
                    silent: HashSet::new(),
                    models: saved.models,
                    brief: String::new(),
                    before,
                    retried: true,
                    asked: false,
                    pauses: 0,
                    died: Died::No,
                    stood_still: None,
                    started: Instant::now(),
                    seq: i64::MAX,
                    since,
                    worded,
                    starting: false,
                    busy: HashSet::new(),
                };
                let out = self.judged(task_id, &panel).await;
                // Changed at the last moment, it is being checked again under an entry of its own.
                let again = self.is_checking(task_id);
                if !again && (out.is_ok() || !self.stopping()) {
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
        self.about_to_check(task_id, "restart");
        self.verify_since(task_id, None, models.as_deref(), since, saved.asked)
            .await
            .map(|_| ())
    }

    /// The panel's verifiers, as far as they are known, and what they answered.
    fn answers(
        &self,
        task_id: &str,
        saved: &Saved,
    ) -> Result<(Vec<String>, HashMap<String, Verdict>), CaptainError> {
        let mut runs = saved.runs.clone();
        let given = self.store.query(|c| {
            let late = match saved.seq {
                Some(seq) => verdicts_since(c, task_id, seq)?,
                None => HashSet::new(),
            };
            Ok::<_, CaptainError>((c.verdict_list(task_id)?, late))
        })?;
        let (all, late) = given;
        let mut verdicts = HashMap::new();
        for v in all {
            let Some(run) = v.verifier_run_id.clone() else {
                continue;
            };
            let known = runs.contains(&run);
            if known || late.contains(&v.id) {
                if !known {
                    runs.push(run.clone());
                }
                verdicts.insert(run, v);
            }
        }
        // Somebody on the panel had not started yet.
        if runs.len() > saved.runs.len() && runs.len() < saved.models.len() {
            runs.clear();
        }
        Ok((runs, verdicts))
    }
}

/// The verdicts recorded on a task after event `seq`.
fn verdicts_since(c: &Core, task_id: &str, seq: i64) -> Result<HashSet<String>, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        since: seq,
        limit: Some(10_000),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let id =
        |e: &captain_core::Event| Some(e.payload.get("verdict")?.get("id")?.as_str()?.to_owned());
    Ok(events
        .iter()
        .filter(|e| e.kind == "task.verdict_recorded")
        .filter_map(id)
        .collect())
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
            handed = to.is_some_and(|i| i == "verify").then_some(e);
        }
    }
    let Some(handed) = handed else {
        return Ok(None);
    };
    let asks = c.ask_all(&AskListParams {
        task_id: Some(task_id.to_owned()),
        ..AskListParams::default()
    })?;
    // Not every card: the restart itself just made one about the worker it interrupted. Nor one
    // about a check that failed for the disk alone, closed so that it is tried again.
    let (owed, asked): (Vec<_>, Vec<_>) = asks
        .iter()
        .filter(|a| {
            matches!(a.kind, AskKind::VerifyFail | AskKind::Stuck) && a.created_at >= handed.ts
        })
        .partition(|a| a.close_reason.as_deref() == Some(WORKS_AGAIN));
    // What the person set to verify is theirs to judge, unless a check of it had begun.
    let ours = handed.actor != "user" || !owed.is_empty();
    Ok((ours && asked.is_empty()).then_some(handed.seq))
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
