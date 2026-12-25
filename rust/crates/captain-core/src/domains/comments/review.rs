//! Comments on lines of a task's diff (protocol 1.42): several written at once, one thread each. Core
//! keeps where they were written and the lines' text; the diff itself is git's, so nothing here
//! says whether the lines are still there.

use std::fmt;

use captain_protocol::IdKind;
use serde::{Deserialize, Serialize};

use super::{ThreadRow, open_thread, root_of};
use crate::domains::tasks::load_task;
use crate::error::{ErrorExt, validation};
use crate::model::{CodeSide, CodeSpot, CommentField, CommentThread, CommentThreadState};
use crate::sql::resolve_id;
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeCommentInput {
    #[serde(flatten)]
    pub at: CodeSpot,
    /// The commented lines as the diff shows them.
    pub quote: String,
    /// The lines right before and after them, to tell repeats apart.
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewParams {
    pub task_id: String,
    pub comments: Vec<CodeCommentInput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewResult {
    pub threads: Vec<CommentThread>,
}

/// `src/a.rs:12-14`, with a mark when the numbers count in the file before the change.
impl fmt::Display for CodeSpot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.path, self.line)?;
        if self.end_line != self.line {
            write!(f, "-{}", self.end_line)?;
        }
        match self.side {
            CodeSide::Old => f.write_str(" (old file)"),
            CodeSide::New => Ok(()),
        }
    }
}

impl Core {
    /// All of them or none: a review half written would be sent half.
    pub fn comment_review(
        &mut self,
        ctx: &Ctx,
        p: &ReviewParams,
    ) -> Result<CommandOutput<ReviewResult>> {
        self.command("comment.review", ctx, p, |tx| {
            let task = load_task(tx.conn, &resolve_id(tx.conn, IdKind::Task, &p.task_id)?)?;
            if task.archived_at.is_some() {
                return Err(
                    validation(format!("task {} is archived", task.id)).hint("restore it first")
                );
            }
            let root_id = root_of(tx.conn, &task.id)?;
            let mut threads = Vec::with_capacity(p.comments.len());
            for c in &p.comments {
                if c.at.end_line < c.at.line {
                    return Err(validation(format!("{}: endLine is before line", c.at)));
                }
                let row = ThreadRow {
                    id: tx.new_id(IdKind::CommentThread)?,
                    task_id: task.id.clone(),
                    root_id: root_id.clone(),
                    field: CommentField::Code,
                    code: Some(c.at.clone()),
                    spot: None,
                    quote: c.quote.clone(),
                    prefix: c.prefix.clone(),
                    suffix: c.suffix.clone(),
                    state: CommentThreadState::Open,
                    label: None,
                    created_at: tx.now().to_owned(),
                    updated_at: tx.now().to_owned(),
                };
                threads.push(open_thread(tx, row, &c.body)?);
            }
            Ok(ReviewResult { threads })
        })
    }
}
