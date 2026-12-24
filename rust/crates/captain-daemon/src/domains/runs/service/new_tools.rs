//! Claude reads its MCP servers once, when it starts. An agent that asked the person to sign in to
//! a connector heard "done" and still had none of its tools (exploratory test 12/23). So the
//! message of the person, Captain or a leader to an agent at rest starts its session again, in the same conversation, when
//! it lacks a connector, or a tool allowed since. Captain does the same for itself
//! (`captain/service/connectors.rs`).

use std::collections::BTreeMap;
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::{Run, RunRole, RunState, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::{Runs, lock};
use crate::run_control::{SendOutcome, StopOptions};

/// A connector's name, and the tools the agent may use beyond reading.
pub type Tools = BTreeMap<String, Vec<String>>;

/// Something in `now` that a session started with `had` does not have. Less than before is no
/// reason: the proxy refuses what was taken away.
#[must_use]
pub fn lacks(had: &Tools, now: &Tools) -> bool {
    now.iter().any(|(name, tools)| {
        had.get(name)
            .is_none_or(|h| tools.iter().any(|t| !h.contains(t)))
    })
}

fn note(origin: Origin, text: &str) -> String {
    let who = if origin == Origin::User {
        "The person writes"
    } else {
        "Quoll or your leader writes"
    };
    format!(
        "[capi] A connector was connected, or more of its tools allowed, since this session started. Quoll started the session again, in the same conversation, so that you have them. Nothing else about your task changed.\n\n{who}:\n{text}"
    )
}

impl Runs {
    /// A message to an agent that is up. One that somebody wrote may start its session again first;
    /// what the daemon says by itself never does.
    pub async fn send_with_tools(
        self: &Arc<Self>,
        run_id: &str,
        text: &str,
        origin: Origin,
    ) -> Result<SendOutcome, CaptainError> {
        let task = self
            .wants_new_tools(&self.get(run_id)?)
            .filter(|_| origin != Origin::System);
        let Some(task) = task else {
            return self.send_to_run(run_id, text, origin).await;
        };
        // One at a time, as every message that resumes a session: another may have done it by now.
        let _one = self.reviving.turn(&task.id).await;
        let up = self.store.query(|c| c.run_carrying_on(run_id))?;
        let id = up.map_or_else(|| run_id.to_owned(), |r| r.id);
        self.send_up(&id, text, origin).await
    }

    /// The same, for a caller whose turn it is (`reviving.rs`).
    pub(super) async fn send_up(
        self: &Arc<Self>,
        run_id: &str,
        text: &str,
        origin: Origin,
    ) -> Result<SendOutcome, CaptainError> {
        let run = self.get(run_id)?;
        let Some(task) = self
            .wants_new_tools(&run)
            .filter(|_| origin != Origin::System)
        else {
            return self.send_to_run(&run.id, text, origin).await;
        };
        tracing::info!(run_id = run.id, "started again for new connector tools");
        let opts = StopOptions {
            finished: true,
            ..StopOptions::default()
        };
        let ended = self.stop_run(&run.id, opts).await?;
        self.go_on_as_new(&ended, &task, note(origin, text), origin)
            .await?;
        Ok(SendOutcome::Queued)
    }

    /// The task of an agent that does nothing now, holds nothing a new process would lose, and
    /// would have more tools in one.
    fn wants_new_tools(&self, run: &Run) -> Option<Task> {
        let at_rest = run.state == RunState::Idle
            && matches!(run.role, RunRole::Worker | RunRole::Leader)
            && run.trial_id.is_none()
            && !run.taken_over
            && !self.opts.safe_mode;
        if !at_rest || !self.resumable(run) || self.had_background_work(&run.id) {
            return None;
        }
        let had = {
            let st = lock(&self.st);
            if st.follow_ups.contains(&run.id)
                || st.stopping.contains(&run.id)
                || st.holding.contains(&run.id)
                || st.queued.get(&run.id).is_some_and(|m| !m.is_empty())
                || st.unread.get(&run.id).is_some_and(|m| !m.is_empty())
            {
                return None;
            }
            st.tools.get(&run.id).cloned()?
        };
        if !lacks(&had, &self.connector_tools(run.role)) || self.has_unsent_words(run) {
            return None;
        }
        let id = run.task_id.as_ref()?;
        let task = self.store.query(|c| c.task_get(id)).ok()?.task.task;
        // One in verify is being judged, and what is over starts no agent.
        let open = matches!(task.intent, TaskIntent::Todo | TaskIntent::Blocked);
        (open && task.archived_at.is_none()).then_some(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(of: &[(&str, &[&str])]) -> Tools {
        let owned = |t: &&str| (*t).to_owned();
        of.iter()
            .map(|(n, t)| ((*n).to_owned(), t.iter().map(owned).collect()))
            .collect()
    }

    #[test]
    fn only_something_new_is_a_reason_to_start_again() {
        let had = tools(&[("jira", &["createIssue"])]);
        assert!(!lacks(&had, &had));
        assert!(!lacks(&had, &tools(&[])));
        assert!(!lacks(&had, &tools(&[("jira", &[])])));
        assert!(lacks(
            &had,
            &tools(&[("jira", &["createIssue", "editIssue"])])
        ));
        assert!(lacks(
            &had,
            &tools(&[("jira", &["createIssue"]), ("slack", &[])])
        ));
    }
}
