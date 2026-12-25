//! A verifier judges the brief it was given when it started. When the task's criteria or brief
//! change under it, its verdict is about a text nobody wants any more (exploratory V2, 12/22: the
//! work passed against the old criteria and landed on main). That verdict is not acted on, and the
//! task is checked again against the new text. A status change (withdraw.rs) goes first.

use std::sync::Arc;

use captain_core::{Core, Event, ReadEventsParams, RunRole};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::{Flight, Seen, Verify};

/// Whether the `after` of a `task.updated` event has a new text for the verifier to judge by.
fn rewords(after: Option<&Value>) -> bool {
    after.is_some_and(|a| a.get("acceptance").is_some() || a.get("brief").is_some())
}

/// Whether `task_id`'s criteria or brief changed after event `worded`, or a decision of a plan it
/// is part of, which it is held against too.
pub(crate) fn reworded_since(c: &Core, task_id: &str, worded: i64) -> Result<bool, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        since: worded,
        limit: Some(10_000),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let own = |e: &Event| e.kind == "task.updated" && rewords(e.payload.get("after"));
    if events.iter().any(own) {
        return Ok(true);
    }
    let mut at = Some(task_id.to_owned());
    while let Some(id) = at {
        let (gone, new) = c.plan_redecided(&id, worded)?;
        if !gone.is_empty() || !new.is_empty() {
            return Ok(true);
        }
        at = c.task_get(&id)?.task.task.parent_id;
    }
    Ok(false)
}

impl Verify {
    /// What a `task.updated` event (`j`) by `actor` asks of verification.
    pub(super) fn updated(&self, task: &str, seq: u64, actor: &str, j: &Value) -> Option<Seen> {
        let after = j.get("payload").and_then(|p| p.get("after"));
        let intent = after.and_then(|a| a.get("intent")).and_then(Value::as_str);
        match intent {
            // An agent handing its task over starts a verification; a person setting verify does
            // not (they may be about to judge it themselves, or will run `capi task verify`).
            Some("verify") if self.auto && actor.starts_with("run:") => {
                let seq = i64::try_from(seq).unwrap_or(i64::MAX);
                Some(Seen::HandedOver(task.to_owned(), seq))
            }
            Some("verify") | None => rewords(after).then(|| Seen::Reworded(task.to_owned())),
            Some(_) => Some(Seen::Moved(task.to_owned())),
        }
    }

    pub(super) fn reworded(&self, task_id: &str, worded: i64) -> Result<bool, CaptainError> {
        self.store.query(|c| reworded_since(c, task_id, worded))
    }

    /// Stops the verifiers of a check whose text changed, rather than pay for the rest of their
    /// work. The check itself ends as when they answer, in `act_on`: it undoes what they changed
    /// and checks again. A check still at its commands reads the task after them.
    pub(super) fn stop_reworded(self: &Arc<Self>, task_id: &str) -> Result<(), CaptainError> {
        let panel = match self.lock().in_flight.get(task_id) {
            Some(Flight::Panel(p)) => Some((p.id, p.worded, p.runs.clone())),
            _ => None,
        };
        let Some((id, worded, runs)) = panel else {
            return Ok(());
        };
        if !self.reworded(task_id, worded)? {
            return Ok(());
        }
        // A leader that judges goes on leading: its answer is awaited, then not acted on.
        let mut verifiers = Vec::new();
        for run in runs {
            if self.store.query(|c| c.run_get(&run))?.run.role == RunRole::Verifier {
                verifiers.push(run);
            }
        }
        let me = Arc::clone(self);
        let task_id = task_id.to_owned();
        tokio::spawn(async move {
            for run in verifiers {
                me.stop_quietly(&run).await;
                if let Some(p) = me.panel_mut(&mut me.lock(), &task_id, id)
                    && !p.verdicts.contains_key(&run)
                {
                    p.silent.insert(run.clone());
                }
                me.settle(&task_id, id, &run);
            }
        });
        Ok(())
    }

    /// Checks a task anew because its text changed while `models` were judging the old one.
    pub(super) async fn check_reworded(
        self: &Arc<Self>,
        task_id: &str,
        models: &[String],
        since: i64,
    ) -> Result<(), CaptainError> {
        self.note(
            task_id,
            "The task's criteria or brief changed while it was being verified, so that check does not count; it is verified again.",
        )?;
        // Somebody may have started one in the meantime: it reads the new text as well.
        if self.is_checking(task_id) {
            return Ok(());
        }
        let models = (!models.is_empty()).then_some(models);
        self.about_to_check(task_id, "reworded");
        self.verify_since(task_id, None, models, since, true)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
