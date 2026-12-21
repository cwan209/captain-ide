//! Changes to the shape of the task list (created, deleted, archived, moved, renamed, cancelled)
//! as news for Captain. Only state changes were news before, so a tree Luke deleted stayed in
//! Captain's head as live work (12/21). The person's own changes are always news; an agent's are
//! news only for top-level tasks or outside a tree someone else drives (`quiet_tree`), where a
//! leader adding and moving subtasks would wake Captain for every step.

use serde_json::Value;

use super::{Captain, actor_label, creator_label};
use crate::run_control::short_id;

impl Captain {
    pub(super) fn structure_news(
        &self,
        kind: &str,
        task_id: &str,
        j: &Value,
        actor: &str,
    ) -> Option<String> {
        let payload = j.get("payload").unwrap_or(&Value::Null);
        let by = creator_label(actor);
        if kind == "task.deleted" {
            // The task is gone, so its place in a tree can't be looked up: always news.
            let title = payload.get("title").and_then(Value::as_str).unwrap_or("");
            let n = payload.get("tasks").and_then(Value::as_u64).unwrap_or(1);
            let with = match n {
                0 | 1 => String::new(),
                2 => ", with its subtask".to_owned(),
                _ => format!(", with its {} subtasks", n - 1),
            };
            return Some(format!(
                "Task {} \"{title}\" was deleted by {by}{with}. It no longer exists: drop it from your plans and never list it as open work. No reply needed.",
                short_id(task_id)
            ));
        }
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task.task;
        let top = task.parent_id.is_none();
        if actor != "user" && !top && self.quiet_tree(task_id) {
            return None;
        }
        let what = format!("{} \"{}\"", short_id(&task.id), task.title);
        let line = match kind {
            "task.created" => {
                // Leaders and Captain's own plans make subtasks all the time; the person's are
                // what Captain must not call unknown.
                if actor != "user" && !top {
                    return None;
                }
                let under = task
                    .parent_id
                    .as_deref()
                    .map_or_else(String::new, |p| format!(" under {}", short_id(p)));
                format!("Task {what} was created{under} by {by}.")
            }
            "task.archived" => {
                format!("Task {what} was archived by {by}, with its subtasks: treat it as closed.")
            }
            "task.unarchived" => format!("Task {what} was taken out of the archive by {by}."),
            "task.moved" => {
                let to = task.parent_id.as_deref().map_or_else(
                    || "to the top level".to_owned(),
                    |p| format!("under {}", short_id(p)),
                );
                format!("Task {what} was moved {to} by {by}.")
            }
            "task.updated" => {
                let after = payload.get("after")?;
                if after.get("intent").and_then(Value::as_str) == Some("cancelled") {
                    format!("Task {what} was cancelled by {}.", actor_label(actor))
                } else {
                    let old = payload.get("before")?.get("title")?.as_str()?;
                    after.get("title")?;
                    format!(
                        "Task {} was renamed by {by}: \"{old}\" is now \"{}\".",
                        short_id(&task.id),
                        task.title
                    )
                }
            }
            _ => return None,
        };
        Some(format!("{line} No reply needed."))
    }
}
