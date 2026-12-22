//! A tree no leader is at work on: what is left of it once its subtasks are done is a check, which
//! needs no leader. It had none when its last subtask finished during an archive (D16, V4), when
//! that subtask was moved under a task nobody had led (V3), or when its leader was stopped.

use std::collections::HashMap;

use captain_core::{RunRole, TaskIntent, TaskNode, TaskPhase};
use captain_protocol::CaptainError;

use super::Leaders;
use super::leaders::{alive, finished};

impl Leaders {
    /// Hands every task of the tree to verification whose subtasks were all finished since its own
    /// status last changed. Not one that failed its check, or that the person took up again, with
    /// nothing new done in it.
    pub(super) async fn check_without_leader(
        &self,
        root: &TaskNode,
        below: &[TaskNode],
        kids: &HashMap<String, Vec<TaskNode>>,
    ) -> Result<(), CaptainError> {
        if self.verify.is_none() {
            return Ok(());
        }
        for n in below.iter().chain([root]) {
            let t = &n.task;
            let own = kids.get(&t.id).map_or(&[][..], Vec::as_slice);
            if !own.iter().all(|c| finished(c.task.intent)) {
                self.lock().told_done.remove(&t.id);
                continue;
            }
            if own.is_empty()
                || t.intent != TaskIntent::Todo
                || t.phase != TaskPhase::Approved
                || !self.store.query(|c| c.news_since_last_status(&t.id))?
                // A worker is resolving its merge conflict and hands it over itself.
                || self
                    .runs_of(&t.id)?
                    .iter()
                    .any(|r| r.role == RunRole::Worker && alive(r))
            {
                continue;
            }
            // Once: a hand-over that could not be recorded is the stall card's to tell.
            if self.lock().told_done.insert(t.id.clone()) {
                self.hand_over(n, &root.task.id).await;
            }
        }
        Ok(())
    }
}
