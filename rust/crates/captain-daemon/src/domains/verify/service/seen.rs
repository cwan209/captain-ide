//! What the check hears of: events of the store, and runs that change.

use std::sync::Arc;

use captain_core::{Run, RunRole, RunState, Verdict};
use serde_json::Value;

use super::died::Died;
use super::{Flight, Verify};
use crate::events::Committed;

/// What a committed batch asks of verification, picked under the store lock.
#[derive(Debug)]
pub(super) enum Seen {
    Verdict(Verdict),
    LeaderAnswer(String),
    PersonAnswer(String),
    /// With the event that did it.
    HandedOver(String, i64),
    /// These tasks were archived.
    Archived(Vec<String>),
    /// Taken out of the archive, at this event.
    Restored(Vec<String>, i64),
    /// The task's status is no longer verify.
    Moved(String),
    /// Its criteria or brief changed.
    Reworded(String),
}

impl Verify {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn pick(&self, batch: &Committed) -> Vec<Seen> {
        let mut out = Vec::new();
        for e in batch.0.iter() {
            let j = &e.json;
            let kind = j.get("type").and_then(Value::as_str).unwrap_or_default();
            let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "task.verdict_recorded" => {
                    let v = j
                        .get("payload")
                        .and_then(|p| p.get("verdict"))
                        .and_then(|v| serde_json::from_value::<Verdict>(v.clone()).ok());
                    if let Some(v) = v.filter(|v| v.verifier_run_id.is_some()) {
                        out.push(Seen::Verdict(v));
                    }
                }
                "ask.answered" if actor.starts_with("run:") => {
                    out.push(Seen::LeaderAnswer(e.entity_id.clone()));
                }
                "ask.answered" if actor == "user" => {
                    out.push(Seen::PersonAnswer(e.entity_id.clone()));
                }
                "task.archived" | "task.unarchived" => {
                    let ids = j.get("payload").and_then(|p| p.get("ids"));
                    let ids: Option<Vec<String>> =
                        ids.and_then(|i| serde_json::from_value(i.clone()).ok());
                    let Some(ids) = ids else { continue };
                    if kind == "task.archived" {
                        out.push(Seen::Archived(ids));
                    } else if self.auto {
                        let seq = i64::try_from(e.seq).unwrap_or(i64::MAX);
                        out.push(Seen::Restored(ids, seq));
                    }
                }
                "task.updated" => out.extend(self.updated(&e.entity_id, e.seq, actor, j)),
                _ => {}
            }
        }
        out
    }

    pub(super) async fn on_seen(self: Arc<Self>, seen: Vec<Seen>) {
        for s in seen {
            let res = match s {
                Seen::Verdict(v) => {
                    self.on_verdict(&v);
                    Ok(())
                }
                Seen::LeaderAnswer(id) => self.after_leader_answer(&id),
                Seen::PersonAnswer(id) => self.after_person_answer(&id).await,
                Seen::HandedOver(task, seq) => self.on_handover(task, seq),
                Seen::Archived(tasks) => {
                    self.drop_archived(&tasks);
                    Ok(())
                }
                Seen::Restored(tasks, seq) => self.on_restored(tasks, seq),
                Seen::Moved(task) => self.drop_withdrawn(&task).map(|_| ()),
                Seen::Reworded(task) => self.stop_reworded(&task),
            };
            if let Err(err) = res {
                tracing::warn!(error = %err, "could not act on a verification event");
            }
        }
    }

    fn on_verdict(self: &Arc<Self>, v: &Verdict) {
        let Some(run_id) = v.verifier_run_id.clone() else {
            return;
        };
        let panel = {
            let mut st = self.lock();
            match st.in_flight.get_mut(&v.task_id) {
                Some(Flight::Panel(p)) if p.runs.contains(&run_id) => {
                    p.verdicts.insert(run_id.clone(), v.clone());
                    Some(p.id)
                }
                _ => None,
            }
        };
        if let Some(id) = panel {
            self.settle(&v.task_id, id, &run_id);
        }
    }

    pub(super) fn on_run_changed(self: &Arc<Self>, run: &Run) {
        let ended = run.state == RunState::Idle || run.state.is_terminal();
        let waiting = if ended {
            self.waiting_for(run)
        } else {
            Vec::new()
        };
        if !waiting.is_empty() {
            for t in waiting {
                if let Err(err) = self.recheck_if_idle(&t, "the person's answer") {
                    tracing::warn!(task = t, error = %err, "could not check a task again");
                }
            }
            return;
        }
        let judging = match run.role {
            RunRole::Verifier if ended => run.task_id.clone(),
            RunRole::Leader => self.judged_by(&run.id),
            _ => None,
        };
        let Some(task_id) = &judging else { return };
        // A headless verifier goes idle after its one turn, a judging leader after the turn the
        // check started. Without a verdict by then it never will.
        let panel = {
            let mut st = self.lock();
            match st.in_flight.get_mut(task_id) {
                Some(Flight::Panel(p)) if run.role == RunRole::Leader && !ended => {
                    p.busy.insert(run.id.clone());
                    None
                }
                Some(Flight::Panel(p))
                    if p.runs.contains(&run.id)
                        && !p.verdicts.contains_key(&run.id)
                        && !p.silent.contains(&run.id)
                        && (run.role == RunRole::Verifier
                            || p.busy.contains(&run.id)
                            || run.state.is_terminal()) =>
                {
                    p.silent.insert(run.id.clone());
                    if run.state == RunState::Exited {
                        p.died = Died::Yes;
                    }
                    // Only one that ended its turn by itself has something left to say. One the
                    // person stopped would come back.
                    p.asked |= run.state != RunState::Idle;
                    Some(p.id)
                }
                _ => None,
            }
        };
        if let Some(id) = panel {
            self.settle(task_id, id, &run.id);
        }
    }
}
