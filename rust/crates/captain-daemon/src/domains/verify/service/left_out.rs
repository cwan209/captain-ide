//! A tree is not verified while finished work under it is missing from its branch.

use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::asks::AskListParams;
use captain_core::{AskKind, AskState, Task};
use captain_protocol::CaptainError;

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
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })?;
        let body = format!("Not verified: {}", describe_left_out(task, &left));
        // The conflict's own card says what to do; a restart finds the same again.
        let told = open.items.iter().any(|a| {
            a.kind == AskKind::Stuck
                && a.route_to == "user"
                && (a.body == body || left.iter().any(|l| a.task_id.as_ref() == Some(&l.task_id)))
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
}
