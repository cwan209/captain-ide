//! A tree's leader verifies its leaves (Luke 12/21). Every fresh verifier reads 20-30k tokens of
//! tools, settings and brief before it looks at the work, and leaf verifiers were 17-25% of a
//! tree's cost in the 12/21 benchmark; the leader's session is already open and its cache warm.
//! Only an idle leader judges, one subtask at a time; when it is busy, gone, or ends its turn
//! without a verdict, a fresh verifier does it as before. The tree's own task keeps a separate
//! verifier. Opt-in (`CAPTAIN_LEADER_VERIFIES_LEAVES=1`): measured on the large benchmark it cost
//! more per leaf than a fresh verifier, because the leader's whole context is read again on every
//! reply; worth trying again once a leader's context is kept small.

use captain_adapters::Origin;
use captain_core::{Run, RunState, Task};
use captain_protocol::CaptainError;

use super::{Flight, Verify};
use crate::run_control::short_id;

impl Verify {
    /// The leader that judges `task`, if one can: a subtask (never the leader's own task) of a
    /// tree whose leader is live, idle and judging nothing else.
    pub(super) fn leaf_judge(&self, task: &Task) -> Result<Option<Run>, CaptainError> {
        if !self.leader_judges || task.parent_id.is_none() {
            return Ok(None);
        }
        let Some(leader) = self.asks.leader_for(&task.id)? else {
            return Ok(None);
        };
        if leader.task_id.as_deref() == Some(task.id.as_str()) || leader.state != RunState::Idle {
            return Ok(None);
        }
        Ok(self.judged_by(&leader.id).is_none().then_some(leader))
    }

    /// The subtask a run was asked to judge and has not answered for yet.
    pub(super) fn judged_by(&self, run_id: &str) -> Option<String> {
        self.lock().in_flight.iter().find_map(|(task, f)| match f {
            Flight::Panel(p)
                if p.runs.iter().any(|r| r == run_id)
                    && !p.verdicts.contains_key(run_id)
                    && !p.silent.contains(run_id) =>
            {
                Some(task.clone())
            }
            _ => None,
        })
    }

    /// Puts the judging leader on panel `id` and hands it the check. A failure takes the panel
    /// down again, as a verifier that fails to start does.
    pub(super) async fn seat_leader(
        &self,
        task_id: &str,
        id: u64,
        leader: Option<Run>,
        brief: &str,
    ) -> Result<Option<String>, CaptainError> {
        let Some(leader) = leader else {
            return Ok(None);
        };
        self.saved.add_run(task_id, id, &leader.id);
        if let Some(p) = self.panel_mut(&mut self.lock(), task_id, id) {
            p.runs.push(leader.id.clone());
        }
        if let Err(err) = self.hand_to_leader(task_id, &leader, brief).await {
            self.lock().in_flight.remove(task_id);
            self.over(task_id, id, true);
            return Err(err);
        }
        Ok(Some(leader.id))
    }

    async fn hand_to_leader(
        &self,
        task_id: &str,
        leader: &Run,
        brief: &str,
    ) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let place = self.worktrees.place(task_id).await?;
        let text = leader_brief(&task.id, &task.title, place.path(), brief);
        self.rt
            .run_control()
            .send_to_run(&leader.id, &text, Origin::System)
            .await?;
        Ok(())
    }
}

fn leader_brief(task_id: &str, title: &str, dir: &str, brief: &str) -> String {
    let id = short_id(task_id);
    format!(
        "[captain] Check the subtask \"{title}\" ({id}) before it counts as done: this time you are its verifier, instead of a separate agent. The work is in `{dir}`, not in your own directory: run every command there (`git -C {dir} …`, `cd {dir} && …`) and change nothing in it. Judge it against its acceptance criteria as they are written, not against what you meant when you wrote them. Record exactly one verdict with `capi verdict record --task-id {id} …` before this turn ends and do nothing else in it: Captain tells the worker the result.\n\n{brief}",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leader_is_sent_to_the_subtask_s_worktree() {
        let b = leader_brief(
            "t_01a2981d5cdd75ab99f68f08a2685cd1",
            "parse",
            "/w/t1",
            "# Verify: parse",
        );
        assert!(b.contains("`git -C /w/t1 …`"), "{b}");
        assert!(
            b.contains("capi verdict record --task-id t_a2685cd1"),
            "{b}"
        );
        assert!(b.ends_with("# Verify: parse"), "{b}");
    }
}
