//! A message whose sender never heard back: the daemon stopped after the message was safe and before
//! it could answer. `capi run send` then reports an error, the sender tries again, and the agent had
//! the message twice (exploratory C7, 12/23: 5 of 10). The next daemon knows such a message again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use captain_adapters::Origin;
use captain_core::{Run, RunRole};
use serde::{Deserialize, Serialize};

use super::{Queued, Runs, lock};

pub(super) const FILE: &str = "unanswered-sends.json";

/// Later, the same words are more likely meant anew.
const REPEATED_WITHIN: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Unanswered {
    run: String,
    /// The agent may be another run by the time the message comes again.
    task: Option<String>,
    role: RunRole,
    text: String,
    origin: Origin,
}

/// What the last daemon left unanswered, and since when this one knows.
pub(super) type Left = Option<(Instant, HashMap<String, Unanswered>)>;

impl Runs {
    /// Call once the message is on disk with the run: from there on it is not lost.
    pub(super) fn not_answered_yet(&self, run: &Run, m: &Queued) {
        let entry = Unanswered {
            run: run.id.clone(),
            task: run.task_id.clone(),
            role: run.role,
            text: m.text.clone(),
            origin: m.origin,
        };
        self.unanswered.set(&m.msg_id, entry);
    }

    pub(super) fn answered(&self, msg_id: &str) {
        // Nobody is told any more: the connections are gone.
        if !self.rt.shutdown.is_cancelled() {
            self.unanswered.forget(msg_id);
        }
    }

    pub(super) fn load_unanswered(&self) {
        let left = self.unanswered.load();
        self.unanswered.update(HashMap::clear);
        lock(&self.st).left_unanswered = Some((Instant::now(), left));
    }

    /// Whether this message is one the last daemon took and could not answer. True only once.
    pub fn sent_before(&self, run_id: &str, text: &str, origin: Origin) -> bool {
        let Ok(run) = self.get(run_id) else {
            return false;
        };
        let mut st = lock(&self.st);
        let Some((_, left)) = st
            .left_unanswered
            .as_mut()
            .filter(|(since, _)| since.elapsed() < REPEATED_WITHIN)
        else {
            return false;
        };
        let same = |u: &Unanswered| {
            u.text == text
                && u.origin == origin
                && (u.run == run.id
                    || u.task.is_some() && u.task == run.task_id && u.role == run.role
                    // There is one Quoll, and it has a new run after each restart.
                    || u.role == RunRole::Captain && run.role == RunRole::Captain)
        };
        let Some(id) = left.iter().find(|(_, u)| same(u)).map(|(id, _)| id.clone()) else {
            return false;
        };
        left.remove(&id);
        tracing::info!(
            run_id,
            msg_id = id,
            "sent again after a restart; it had arrived"
        );
        true
    }
}
