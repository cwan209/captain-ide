//! Which message of the person's a task comes from, kept in the history so that the chat can mark
//! the message once the task is done (Luke 12/22: ✅ only for work that really is). A wrong mark is
//! worse than none, so a task whose message is in doubt gets no row.

use captain_adapters::InputState;
use captain_core::{CaptainMessageKind, Origin};
use serde_json::Value;

use super::{Captain, ChatRow};

impl Captain {
    /// Captain created this task. The row reads `task <id> created`, under the message's turn.
    pub(super) fn made(&self, task_id: &str, event: &Value) {
        let parent = event
            .pointer("/payload/task/parentId")
            .and_then(Value::as_str);
        let Some(cause) = self.lock().chat.made(task_id, parent) else {
            return;
        };
        let (Some(me), Some(live)) = (self.me.upgrade(), self.live()) else {
            return;
        };
        let row = ChatRow {
            turn_id: cause.turn_id,
            origin: Origin::User,
            kind: CaptainMessageKind::Event,
            body: format!("task {task_id} created"),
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
