//! A leaf split while its worker runs (live-tree black-box, 12/21). Luke 12/21: it depends on how
//! much the worker has done. Little (under [`KEEP_LINES`] changed lines in its worktree): stop it,
//! its subtasks take over. More: let it go on beside its subtasks. Either way the subtasks start
//! at once. Decided once per worker run.

use std::collections::HashMap;
use std::path::Path;

use captain_core::{RunRecord, RunRole, RunState, TaskIntent, TaskNode};
use captain_protocol::CaptainError;

use crate::domains::git::worktrees::Worktrees;
use crate::run_control::StopOptions;

use super::handover_told::has_open_question;
use super::leaders::alive;
use super::{Leaders, Scheduler};

/// Changed lines (added + removed, uncommitted and new files included) from which a worker's
/// work on a split task is kept going.
pub const KEEP_LINES: i64 = 20;

/// (task, run) for each split task whose own worker is still on it: a live worker run, task not
/// handed over yet, and children now.
pub(super) fn split_while_working(
    nodes: &HashMap<String, TaskNode>,
    active: &[RunRecord],
) -> Vec<(String, String)> {
    let open = |id: &str| {
        nodes.values().any(|n| {
            n.task.parent_id.as_deref() == Some(id)
                && n.task.archived_at.is_none()
                && !matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
        })
    };
    active
        .iter()
        .filter(|r| r.run.role == RunRole::Worker && r.run.trial_id.is_none())
        .filter_map(|r| Some((r.run.task_id.clone()?, r.run.id.clone())))
        .filter(|(id, _)| {
            nodes.get(id).is_some_and(|n| {
                matches!(n.task.intent, TaskIntent::Todo | TaskIntent::Blocked) && open(id)
            })
        })
        .collect()
}

/// Lines its worker changed, or None when there is no worktree to look at (a no-repo task).
async fn changed_lines(sched: &Scheduler, wt: &Worktrees, task: &str) -> Option<i64> {
    let rec = sched
        .store
        .query(|c| c.worktree_for_task(task))
        .ok()
        .flatten()?;
    if rec.removed_at.is_some() || !Path::new(&rec.path).exists() {
        return None;
    }
    let base = wt.own_base(&rec).await.ok()?;
    let (_, ins, del) = wt.diff_size(Path::new(&rec.path), &base).await;
    Some(ins + del)
}

impl Scheduler {
    /// Decide, once, for each task split while its worker runs.
    pub(super) async fn settle_splits(&self) {
        let found = self.store.query(|c| {
            let nodes = c.task_nodes()?;
            Ok(split_while_working(&nodes, &c.runs_active()?))
        });
        let found = match found {
            Ok(f) => f,
            Err(err) => {
                tracing::warn!(error = %err, "could not look for split tasks");
                return;
            }
        };
        for (task, run) in found {
            if !self.lock().split_seen.insert(run.clone()) {
                continue;
            }
            let Some(wt) = &self.worktrees else { continue };
            // Without a worktree there is nothing to measure: keep the work going.
            let Some(lines) = changed_lines(self, wt, &task).await else {
                continue;
            };
            if lines >= KEEP_LINES {
                tracing::info!(task, run, lines, "split: worker kept beside its subtasks");
                continue;
            }
            // Its job moved to the subtasks: not a failure.
            let opts = StopOptions {
                finished: true,
                ..StopOptions::default()
            };
            match self.rt.run_control().stop_run(&run, opts).await {
                Ok(_) => {
                    tracing::info!(
                        task,
                        run,
                        lines,
                        "split: worker stopped, subtasks take over"
                    );
                }
                Err(err) => {
                    tracing::warn!(task, run, error = %err, "split: could not stop the worker");
                }
            }
        }
    }
}

impl Leaders {
    /// Whether a task whose subtasks are all finished is left to a worker of its own, which hands it
    /// over itself: one resolving a merge conflict (D14), or one kept here that is still at work.
    /// Not one that ended its turn while subtasks were open: its hand-over was held back or never
    /// asked for, it does not come again, and the task was never checked (12/23).
    pub(super) fn worker_hands_over(&self, task_id: &str) -> Result<bool, CaptainError> {
        let rc = self.rt.run_control();
        for r in self.runs_of(task_id)? {
            if r.role != RunRole::Worker || !alive(&r) {
                continue;
            }
            let through = r.state == RunState::Idle
                && !rc.has_background_work(&r.id)
                && self.store.query(|c| {
                    Ok(c.subtask_ended_since_idle(task_id, &r.id)?
                        && !has_open_question(c, &r, task_id)?)
                })?;
            if !through {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use serde_json::json;

    use super::super::{Leaders, Scheduler, SchedulerConfig};
    use crate::testkit::Harness;
    use captain_core::{RunRole, TaskIntent};

    async fn create(h: &Harness, title: &str, parent: Option<&str>) -> String {
        let mut p = json!({"title": title, "brief": "b", "acceptance": "a"});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
        }
        h.ok("task.create", p).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[tokio::test]
    async fn subtasks_of_a_task_still_worked_on_start_at_once() {
        let h = Harness::new(true).await;
        let root = create(&h, "root", None).await;
        let a = create(&h, "a", Some(&root)).await;
        h.agent(RunRole::Worker, Some(&a));
        let a1 = create(&h, "a1", Some(&a)).await;
        let s = Scheduler::new(
            Arc::clone(&h.rt),
            Arc::clone(&h.store),
            Arc::new(Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None)),
            None,
            SchedulerConfig {
                enabled: true,
                max_workers: 3,
                settle: Duration::from_millis(10),
            },
        );
        let picked: Vec<String> = s.pick().unwrap().into_iter().map(|n| n.task.id).collect();
        assert!(picked.contains(&a1));
        let nodes = h.store.query(captain_core::Core::task_nodes).unwrap();
        let active = h.store.query(captain_core::Core::runs_active).unwrap();
        let found = super::split_while_working(&nodes, &active);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, a);
        // D14: with its subtasks finished, the worker is there for a merge conflict.
        crate::testkit::set_intent(&h.store, &a1, TaskIntent::Done);
        let nodes = h.store.query(captain_core::Core::task_nodes).unwrap();
        assert!(super::split_while_working(&nodes, &active).is_empty());
        crate::testkit::set_intent(&h.store, &a1, TaskIntent::Todo);
        // No worktree to measure: the worker is kept, and the decision is made once.
        s.settle_splits().await;
        assert!(s.lock().split_seen.contains(&found[0].1));
    }
    fn to(h: &Harness, run: &str, state: &str) {
        let p = serde_json::from_value(
            json!({"id": run, "to": state, "confidence": "certain", "signal": "test"}),
        )
        .unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }

    /// 12/23: a worker kept beside its subtasks had handed over early and sat idle; the task was
    /// left to it for good.
    #[tokio::test]
    async fn a_kept_worker_holds_the_check_only_while_it_will_hand_over() {
        let h = Harness::new(true).await;
        let root = create(&h, "root", None).await;
        let a = create(&h, "a", Some(&root)).await;
        let run = h.agent(RunRole::Worker, Some(&a)).run.unwrap().id;
        let a1 = create(&h, "a1", Some(&a)).await;
        let leaders = Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None);
        let done = |id: &str| crate::testkit::set_intent(&h.store, id, TaskIntent::Done);
        done(&a1);
        assert!(leaders.worker_hands_over(&a).unwrap(), "still at work");
        to(&h, &run, "idle");
        assert!(
            leaders.worker_hands_over(&a).unwrap(),
            "its turn ended after the subtask (D14): it is reminded"
        );
        let a2 = create(&h, "a2", Some(&a)).await;
        done(&a2);
        assert!(
            !leaders.worker_hands_over(&a).unwrap(),
            "idle before it ended"
        );

        let ask = json!({"body": "Which one?", "taskId": a, "runId": run, "kind": "question"});
        let p = serde_json::from_value(ask).unwrap();
        h.store
            .command_as(&format!("run:{run}"), |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
        assert!(
            leaders.worker_hands_over(&a).unwrap(),
            "it waits for an answer"
        );
    }
}
