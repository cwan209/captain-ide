//! A split or a merge takes the text a comment is on to another task, or away. The comment goes
//! along: left behind, it stood in nobody's brief any more, and what the person had asked for was
//! never built (exploratory HS191, 12/26).

use rusqlite::Connection;
use serde_json::json;

use super::{ThreadRow, field_text, locate, thread_of, thread_rows};
use crate::Result;
use crate::model::{CommentField, CommentThreadState, Task};
use crate::sql::{execute, object};
use crate::tx::Tx;

/// The threads on a task that its agent would read now. Taken before its text changes.
pub(crate) struct Carried(Vec<ThreadRow>);

pub(crate) fn open_on(conn: &Connection, task: &Task) -> Result<Carried> {
    let mut open = Vec::new();
    for row in thread_rows(conn, "task_id = ?1 AND state = 'open'", &[&task.id])? {
        // A comment on code or a mockup is about a file, which stays where it is.
        if matches!(row.field, CommentField::Code | CommentField::Mockup) {
            continue;
        }
        let t = thread_of(conn, row.clone())?;
        // Advice to split or merge this very task is spent now.
        let spent = t
            .label
            .as_deref()
            .is_some_and(|l| l.starts_with("reshape:"))
            && t.comments.iter().all(|c| c.author != "user");
        if t.state == CommentThreadState::Open && !spent {
            open.push(row);
        }
    }
    Ok(Carried(open))
}

impl Carried {
    /// Puts each thread on the first of `now` that has its text. One whose text is in none of them
    /// is about the first as a whole from now on.
    pub(crate) fn settle(self, tx: &mut Tx<'_>, now: &[&Task]) -> Result<()> {
        let Some(first) = now.first() else {
            return Ok(());
        };
        for row in self.0 {
            let mut home = None;
            if row.field != CommentField::Node {
                for t in now {
                    let text = field_text(tx.conn, &t.id, row.field)?.unwrap_or_default();
                    if locate(&text, &row.quote, &row.prefix, &row.suffix).is_some() {
                        home = Some((*t, row.field));
                        break;
                    }
                }
            }
            let (task, field) = home.unwrap_or((first, CommentField::Node));
            if task.id == row.task_id && field == row.field {
                continue;
            }
            let moved = ThreadRow {
                task_id: task.id.clone(),
                field,
                updated_at: tx.now().to_owned(),
                ..row
            };
            execute(
                tx.conn,
                "UPDATE comment_threads SET task_id = ?1, field = ?2, updated_at = ?3 WHERE id = ?4",
                &[
                    &moved.task_id,
                    &moved.field.as_str(),
                    &moved.updated_at,
                    &moved.id,
                ],
            )?;
            tx.emit(
                "comment.reopened",
                "task",
                &moved.task_id,
                object(json!({
                    "threadId": moved.id, "state": moved.state, "updatedAt": moved.updated_at,
                    "thread": moved,
                })),
            )?;
        }
        Ok(())
    }
}
