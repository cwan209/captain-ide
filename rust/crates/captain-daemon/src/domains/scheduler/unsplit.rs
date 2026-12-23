//! A top-level task approved without subtasks after its leader planned it (exploratory test Y2,
//! 12/22): one worker does it, as for a small draft nobody planned. The planning leader's run held
//! the task for good, so nothing started while the task read as running.

use captain_core::domains::asks::DismissParams;
use captain_core::domains::runs::RunListParams;
use captain_core::{
    AskKind, AskListParams, AskState, Core, Run, RunRole, RunState, TaskIntent, TaskNode, TaskPhase,
};
use captain_protocol::CaptainError;

use super::Leaders;
use super::leaders::alive;
use crate::domains::runs::service::early_exit::never_worked;

/// The leader runs of a task whose approved plan is the task itself and that no worker has taken
/// yet. `None`: not such a task. One that lost its subtasks after they were approved is not: a
/// worker would do their work over.
fn planned_whole(c: &Core, n: &TaskNode) -> Result<Option<Vec<Run>>, CaptainError> {
    if n.task.parent_id.is_some()
        || n.child_count > 0
        || n.current_run_id.is_none()
        || n.task.archived_at.is_some()
        || n.task.phase != TaskPhase::Approved
        || n.task.intent != TaskIntent::Todo
    {
        return Ok(None);
    }
    let runs: Vec<Run> = c
        .run_list(&RunListParams {
            task_id: Some(n.task.id.clone()),
            limit: Some(200),
            ..RunListParams::default()
        })?
        .items;
    if runs
        .iter()
        .any(|r| r.role == RunRole::Worker && r.trial_id.is_none())
        || !c.approved_from_draft(&n.task.id)?
        || c.had_approved_subtask(&n.task.id)?
    {
        return Ok(None);
    }
    Ok(Some(
        runs.into_iter()
            .filter(|r| r.role == RunRole::Leader)
            .collect(),
    ))
}

/// The run that ended before its first turn, if that is the last the task had.
pub(super) fn failed_start(c: &Core, n: &TaskNode) -> Result<Option<Run>, CaptainError> {
    let Some(run) = &n.current_run_id else {
        return Ok(None);
    };
    Ok(Some(c.run_get(run)?.run).filter(|r| r.role == RunRole::Worker && never_worked(r)))
}

/// Whether the task's work may start: no run took it yet, or a person reopened it since (#254).
/// A leader that only planned it did not take it, nor did a run that ended before its first turn.
pub(super) fn not_taken(c: &Core, n: &TaskNode) -> Result<bool, CaptainError> {
    let Some(run) = &n.current_run_id else {
        return Ok(true);
    };
    Ok(never_worked(&c.run_get(run)?.run)
        || c.reopened_since_run(&n.task.id, run)?
        || planned_whole(c, n)?.is_some())
}

/// The recorded leader was gone before the tree had any of its subtasks: it only planned a task
/// that was split later, so the tree has no leader yet.
pub(super) fn left_before_split(leader: &Run, below: &[TaskNode]) -> bool {
    leader
        .ended_at
        .as_ref()
        .is_some_and(|end| below.iter().all(|n| n.task.created_at > *end))
}

impl Leaders {
    /// The plan is approved and has nothing to lead: its leader ends, so that the worker starts
    /// and the task does not read as running meanwhile. A turn under way ends first: it may still
    /// be writing the brief the worker gets.
    pub(super) async fn end_planning(&self, root: &TaskNode) -> Result<(), CaptainError> {
        let Some(leaders) = self.store.query(|c| planned_whole(c, root))? else {
            return Ok(());
        };
        let live: Vec<&Run> = leaders.iter().filter(|r| alive(r)).collect();
        if live.iter().any(|r| r.state == RunState::Working) {
            return Ok(());
        }
        for run in live {
            self.stop(&run.id, &root.task.id).await;
            self.close_questions(root, run)?;
        }
        Ok(())
    }

    /// Its open questions about the plan are settled by the approval, and nobody is left to hear
    /// an answer.
    fn close_questions(&self, root: &TaskNode, leader: &Run) -> Result<(), CaptainError> {
        let (open, own) = self.store.query(|c| {
            let open = c.ask_all(&AskListParams {
                task_id: Some(root.task.id.clone()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })?;
            Ok((open, c.run_and_before(&leader.id)?))
        })?;
        for ask in open {
            let by = ask.author.strip_prefix("run:");
            let its_own = by.is_some_and(|by| own.iter().any(|id| id == by));
            if ask.kind != AskKind::Question || !its_own {
                continue;
            }
            let p = DismissParams {
                id: ask.id,
                reason: Some("the plan was approved".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "unsplit_tests.rs"]
mod tests;
