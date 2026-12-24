//! A tree is not verified while finished work under it is missing from its branch.

use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::asks::{AskListParams, DismissParams};
use captain_core::{Ask, AskKind, AskState, Task};
use captain_protocol::{AskReason, CaptainError};

use super::Verify;
use crate::domains::git::worktrees::describe_left_out;

/// How long a conflict found just now may take to go back to a worker (`git/integration.rs`),
/// which reopens this task too: then there is nothing to tell the person.
const SEND_BACK_POLLS: u32 = 25;
const POLL: Duration = Duration::from_millis(200);

impl Verify {
    /// Whether finished work is missing from the task's branch; the person has a card then, unless
    /// a worker is already on it.
    pub(super) async fn work_left_out(self: &Arc<Self>, task: &Task) -> Result<bool, CaptainError> {
        for _ in 0..SEND_BACK_POLLS {
            if self.worktrees.left_out(&task.id).await?.is_empty() {
                return Ok(false);
            }
            if self.drop_withdrawn(&task.id)? {
                return Ok(true);
            }
            tokio::time::sleep(POLL).await;
        }
        let left = self.worktrees.left_out(&task.id).await?;
        if left.is_empty() {
            return Ok(false);
        }
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        let body = format!(
            "Not verified: {}",
            describe_left_out(task, &self.worktrees.branch_of(&task.id), &left)
        );
        // The conflict's own card says what to do, or the one about what stops every merge here
        // (one of the person's own is not finished); a restart finds the same again.
        let told = open.iter().any(|a| {
            a.kind == AskKind::Stuck
                && a.route_to == "user"
                && (a.text() == body
                    || is_not_merged(a, &task.id)
                    || left.iter().any(|l| a.task_id.as_ref() == Some(&l.task_id)))
        });
        if !told {
            tracing::warn!(
                task = task.id,
                missing = left.len(),
                "not verified: finished subtasks are not in its branch"
            );
            self.stuck(&task.id, body)?;
        }
        Ok(true)
    }

    /// Merging works again: the card that says it does not (`git/integration/not_merged.rs`) is over,
    /// also when what merges next conflicts.
    pub(super) fn close_not_merged(&self, task_id: &str) {
        let closed = self
            .store
            .query(|c| {
                c.ask_all(&AskListParams {
                    task_id: Some(task_id.to_owned()),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })
            .and_then(|open| {
                for a in open.into_iter().filter(|a| is_not_merged(a, task_id)) {
                    let p = DismissParams {
                        id: a.id,
                        reason: Some("merged".into()),
                    };
                    self.store
                        .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
                }
                Ok(())
            });
        if let Err(e) = closed {
            tracing::warn!(task = task_id, error = %e, "could not close the card of a failed merge");
        }
    }
}

fn is_not_merged(ask: &Ask, task_id: &str) -> bool {
    ask.is_for(AskReason::MergeFailed) && ask.task_id.as_deref() == Some(task_id)
}
