//! Files somebody changed in a finished task's folder and did not commit. Only commits reach the
//! result. An edit made during the check gets a card, but one made just before the check looked at
//! the folder, or after the task was done, was nowhere on the page nor in main (exploratory TQ39,
//! 12/23). The files are kept; the diff says so.

use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::Code;

/// How the line begins, with the files after it. The desktop app shows it in the person's
/// language: keep the two alike.
pub const NOT_IN_RESULT: &str =
    "changed in the task's folder but not committed, so not in the result: ";

/// Files named; the rest are counted.
const NAMED: usize = 5;

impl Code {
    /// The note of a diff of `task`, with a line for such files.
    pub(super) async fn with_uncommitted(
        &self,
        task: &Task,
        note: Option<String>,
    ) -> Result<Option<String>, CaptainError> {
        if task.intent != TaskIntent::Done {
            return Ok(note);
        }
        let dir = self.worktrees.path_for(&task.id);
        let files = self.worktrees.dirty_files(Path::new(&dir)).await?;
        if files.is_empty() {
            return Ok(note);
        }
        let mut line = format!(
            "{NOT_IN_RESULT}{}",
            files[..files.len().min(NAMED)].join(", ")
        );
        if files.len() > NAMED {
            line = format!("{line} (+{})", files.len() - NAMED);
        }
        Ok(Some(note.map_or(line.clone(), |n| format!("{n}\n{line}"))))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create};

    #[tokio::test]
    async fn a_finished_task_names_what_was_not_committed() {
        let h = Harness::new(true).await;
        let id = create(&h.store, json!({"title": "a"})).id;
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        let cwd = Path::new(&w.path);
        commit_file(cwd, "work.txt", "a\n");
        std::fs::write(cwd.join("mine.txt"), "by hand\n").unwrap();
        // While it is at work, what is not committed may still be.
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["note"], json!(null));

        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}}),
        )
        .await;
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["note"], format!("{}mine.txt", super::NOT_IN_RESULT));

        std::fs::remove_file(cwd.join("mine.txt")).unwrap();
        let d = h.ok("code.diff", json!({"taskId": id})).await;
        assert_eq!(d["note"], json!(null));
    }
}
