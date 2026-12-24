//! The person was told that a task is done, and what Captain merged into its PR since then broke it
//! (`git/ship/recheck.rs`): they hear it before they merge, or that what they merged is broken.

use serde_json::Value;

use super::Captain;
use crate::domains::git::ship::recheck::{BROKEN, TOO_LATE};

impl Captain {
    pub(super) fn broken_news(&self, task_id: &str, event: &Value) -> Option<String> {
        let text = event.pointer("/payload/text").and_then(Value::as_str)?;
        if !text.starts_with(&format!("It {BROKEN}")) {
            return None;
        }
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task.task;
        let what = self.task_ref(&task.id, &task.title);
        if text.contains(TOO_LATE) {
            return Some(format!(
                "The PR of task {what} {BROKEN}: Captain had merged other work into it after its check. The PR is merged already, so the default branch fails the same way. Its agent mends that now and it comes as a new PR. Tell the person once with `capi captain say`, in one sentence."
            ));
        }
        Some(format!(
            "The PR of task {what} {BROKEN}: Captain had merged other work into it after its check. Its agent mends that now. If you told the person that this task is done or can be merged, tell them once with `capi captain say`, in one sentence: not to merge this PR yet, it is being mended. Else no reply is needed."
        ))
    }
}
