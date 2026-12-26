//! What a tree's leader hears beside a subtask's new state. A finished one that is opened again had
//! others built on it, and only the leader can tell whether they still fit (exploratory TQ37, 12/23).

use captain_core::{Core, TaskIntent};
use captain_protocol::CaptainError;

use super::super::took::took;
use super::Leaders;

impl Leaders {
    /// The sentence after `is now <intent>.`, or nothing.
    pub(super) fn about_move(
        &self,
        id: &str,
        before: Option<&str>,
        intent: &str,
        actor: &str,
    ) -> Result<String, CaptainError> {
        // The person's 标为卡住 is a pause (#663): not a problem for the leader to solve.
        if intent == "blocked" && actor == "user" {
            return Ok(" The person paused it: leave it, and its subtasks, until they set it back to todo.".to_owned());
        }
        // The person's word too, said to Captain. The leader cannot undo it (`tasks/decided.rs`).
        if intent == "blocked" && actor == "captain" {
            return Ok(
                " Quoll paused it: leave it, and its subtasks, until it is set back to todo."
                    .to_owned(),
            );
        }
        if intent == "todo" && actor == "system" && self.has_conflict(id)? {
            return Ok(" Quoll sent it back to a worker to resolve a merge conflict: leave it, that worker hands it over again.".to_owned());
        }
        if intent == "todo" && before == Some("done") {
            return self.built_on(id);
        }
        if intent == "done" {
            let now = self.rt.clock.now_ms();
            let took = self.store.query(|c| {
                let n = c.task_get(id)?.task;
                if n.child_count > 0 {
                    return Ok(None);
                }
                took(c, &n.task, now)
            })?;
            return Ok(took.map_or_else(String::new, |t| format!(" It took {}.", t.said())));
        }
        Ok(String::new())
    }

    /// Empty when no other task builds on `id`.
    fn built_on(&self, id: &str) -> Result<String, CaptainError> {
        let names = self.store.query(|c: &Core| {
            let mut out = Vec::new();
            for b in c.task_get(id)?.blocks {
                let t = c.task_get(&b)?.task.task;
                if t.intent != TaskIntent::Cancelled {
                    out.push(format!("\"{}\" ({})", t.title, t.intent.as_str()));
                }
            }
            Ok(out)
        })?;
        if names.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(
            " It was done and is worked on again; {} built on it. Read what it asks now, and once it is done again, reopen or change what no longer fits.",
            names.join(", ")
        ))
    }
}
