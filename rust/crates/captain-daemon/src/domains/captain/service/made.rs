//! Which message of the person's a task comes from, kept in the history so that the chat can mark
//! the message once the task is done (Luke 12/22: ✅ only for work that really is). A wrong mark is
//! worse than none, so a task whose message is in doubt gets no row.

use captain_adapters::InputState;
use captain_core::{CaptainMessageKind, Origin};
use serde_json::Value;

use super::{Captain, ChatRow};
use crate::domains::captain::chat::Cause;

impl Captain {
    /// Captain created this task. The row reads `task <id> created`, under the message's turn.
    pub(super) fn made(&self, task_id: &str, event: &Value) {
        let parent = event
            .pointer("/payload/task/parentId")
            .and_then(Value::as_str);
        let Some(cause) = self.lock().chat.made(task_id, parent) else {
            return;
        };
        self.came_from(cause, format!("task {task_id} created"));
    }

    /// Captain wrote a task's brief anew: `task <id> changed`, under the message's turn. The task's
    /// agents and its check then read the person's words themselves, as they do for a new task:
    /// "until 18:00, not 23:00", put into a brief, was held against the approved plan (12/25).
    pub(super) fn reworded(&self, task_id: &str, event: &Value) {
        let after = event.pointer("/payload/after");
        let said = |k: &&str| after.is_some_and(|a| a.get(k).is_some());
        if ["title", "brief", "acceptance"].iter().any(said) {
            self.changed_for(task_id);
        }
    }

    /// The same for a message Captain sent to the task's agent.
    pub(super) fn changed_for(&self, task_id: &str) {
        let cause = self.lock().chat.changed(task_id);
        if let Some(cause) = cause {
            self.came_from(cause, format!("task {task_id} changed"));
        }
    }

    fn came_from(&self, cause: Cause, body: String) {
        let (Some(me), Some(live)) = (self.me.upgrade(), self.live()) else {
            return;
        };
        let row = ChatRow {
            turn_id: cause.turn_id,
            origin: Origin::User,
            kind: CaptainMessageKind::Event,
            body,
            ok: None,
        };
        // Claude's log can take a second: not inside the listener, which files its other output.
        tokio::spawn(async move {
            for text in &cause.later {
                if !matches!(
                    me.runs.input_state(&live, text).await,
                    Ok(InputState::Queued)
                ) {
                    return;
                }
            }
            me.record_logged(&live.id, &row);
        });
    }
}
