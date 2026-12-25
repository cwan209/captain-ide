//! Which message of the person's a task comes from, kept in the history so that the chat can mark
//! the message once the task is done (Luke 12/22: ✅ only for work that really is). A wrong mark is
//! worse than none, so a task whose message is in doubt gets a row that marks nothing. The briefs
//! read that one too: "all or nothing, no part payment", said five seconds after a question and read
//! with it, stood in no brief, and the worker asked whether the person had said it (real Claude,
//! 12/25).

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
        self.came_from(&cause, task_id, "created");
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
            self.came_from(&cause, task_id, "changed");
        }
    }

    fn came_from(&self, cause: &Cause, task_id: &str, how: &str) {
        let (Some(me), Some(live)) = (self.me.upgrade(), self.live()) else {
            return;
        };
        let row = |turn_id: &String, origin: Origin, how: &str| ChatRow {
            turn_id: turn_id.clone(),
            origin,
            kind: CaptainMessageKind::Event,
            body: format!("task {task_id} {how}"),
            ok: None,
        };
        let sure: Vec<ChatRow> = (cause.turn_ids.iter().filter(|_| cause.sure))
            .map(|t| row(t, Origin::User, how))
            .collect();
        let perhaps = |t: &String| row(t, Origin::System, "perhaps");
        let own: Vec<ChatRow> = cause.turn_ids.iter().map(perhaps).collect();
        let later: Vec<(String, ChatRow)> = (cause.later.iter())
            .map(|(t, wire)| (wire.clone(), perhaps(t)))
            .collect();
        // Claude's log can take a second: not inside the listener, which files its other output.
        tokio::spawn(async move {
            let mut read = Vec::new();
            for (wire, row) in later {
                let state = me.runs.input_state(&live, &wire).await;
                if !matches!(state, Ok(InputState::Queued)) {
                    read.push(row);
                }
            }
            let rows = if read.is_empty() && !sure.is_empty() {
                sure
            } else {
                own.into_iter().chain(read).collect()
            };
            for row in &rows {
                me.record_logged(&live.id, row);
            }
        });
    }
}
