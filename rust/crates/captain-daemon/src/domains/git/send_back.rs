//! A finished task goes back to its agent: its branch does not merge, or no longer passes its
//! checks once merged. Used for a subtask and its parent's branch (`integration.rs`), and for a
//! tree and the default branch (`ship/landing.rs`).

use std::sync::Arc;
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::tasks::{LogParams, TaskPatch, UpdateParams};
use captain_core::{Run, RunListParams, RunRole, RunState, Task, TaskIntent};
use captain_protocol::CaptainError;

use crate::domains::lessons::giving;
use crate::run_control::{Resume, StartRunRequest};
use crate::runtime::Runtime;
use crate::store::Store;

pub(super) struct SendBack<'a> {
    pub rt: &'a Runtime,
    pub store: &'a Arc<Store>,
    /// How long to wait for the finished task's agent to stop before resuming its session.
    pub stop_wait: Duration,
}

impl SendBack<'_> {
    /// Who works on `task`: the leader of a tree, else a worker.
    pub fn role(&self, task: &Task) -> Result<RunRole, CaptainError> {
        let leads = task.parent_id.is_none()
            && self
                .store
                .query(captain_core::Core::task_nodes)?
                .values()
                .any(|n| {
                    n.task.archived_at.is_none() && n.task.parent_id.as_deref() == Some(&task.id)
                });
        Ok(if leads {
            RunRole::Leader
        } else {
            RunRole::Worker
        })
    }

    /// Reopens `task` with `log` in its history, and tells its agent `note`: in its own session,
    /// which knows the work and costs less than a fresh read, else in a new one.
    pub async fn send(&self, task: &Task, log: String, note: &str) -> Result<Run, CaptainError> {
        let role = self.role(task)?;
        // A live leader is stopped only while its tree is finished (`scheduler/leaders.rs`):
        // reopened before that, it would go on beside the one started here.
        if role == RunRole::Leader {
            self.stopped(&task.id, role).await?;
        }
        let log = LogParams {
            id: task.id.clone(),
            kind: "note".into(),
            text: log,
        };
        self.store
            .command_as("system", |c, ctx| c.task_log(ctx, &log))?;
        self.reopen_and_start(task, role, note).await
    }

    /// The rest of a [`Self::send`] that a stop of the daemon cut off after its log.
    pub async fn again(&self, task: &Task, note: &str) -> Result<Run, CaptainError> {
        self.reopen_and_start(task, self.role(task)?, note).await
    }

    async fn reopen_and_start(
        &self,
        task: &Task,
        role: RunRole,
        note: &str,
    ) -> Result<Run, CaptainError> {
        // Since `task` was read, its branch was fetched and its leader's end was waited for: Captain
        // or the person can have reopened it by now, and the agent they gave it to is told instead
        // of asking the person about a conflict of versions (real use, 12/23).
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        let same = now.intent == task.intent && now.archived_at == task.archived_at;
        if now.intent == TaskIntent::Todo {
            if !same && let Some(r) = self.told(&task.id, role, note).await? {
                return Ok(r);
            }
        } else {
            let reopen = UpdateParams {
                id: task.id.clone(),
                expect_version: if same { now.version } else { task.version },
                patch: TaskPatch {
                    intent: Some(TaskIntent::Todo),
                    ..TaskPatch::default()
                },
            };
            self.store
                .command_as("system", |c, ctx| c.task_update(ctx, &reopen))?;
        }

        let prev = self.stopped(&task.id, role).await?;
        let (model, effort) =
            crate::domains::tasks::inherit::model_and_effort(self.store, task, role)?;
        let model = model
            .or_else(|| prev.as_ref().map(|r| r.model.clone()))
            .unwrap_or_else(|| self.rt.config.default_model.clone());
        let mut base = StartRunRequest::new(&task.id, role, String::new(), model);
        base.effort = effort;
        let rc = self.rt.run_control();
        if let Some(prev) = prev.filter(|r| r.session_ref.is_some()) {
            let mut req = base.clone();
            req.brief = note.to_owned();
            req.resume = Some(Resume {
                from: prev.id.clone(),
                note: Some(note.to_owned()),
            });
            match rc.start_run(req, "system").await {
                Ok(r) => return Ok(r),
                Err(e) => {
                    if let Some(r) = self.told(&task.id, role, note).await? {
                        return Ok(r);
                    }
                    tracing::warn!(task = task.id, run = prev.id, error = %e, "could not resume the agent; starting a fresh one");
                }
            }
        }
        let brief = giving::hand(self.rt, self.store, &task.id, role).await?;
        let mut req = base;
        req.brief = format!("{brief}\n\n{note}");
        match rc.start_run(req, "system").await {
            Ok(r) => Ok(r),
            Err(e) => self.told(&task.id, role, note).await?.ok_or(e),
        }
    }

    /// The scheduler gives a reopened tree a leader too, and can be first: that one did not know
    /// why the task was open, and the person got a card (exploratory LD52, 12/23). It is told here.
    async fn told(
        &self,
        task_id: &str,
        role: RunRole,
        note: &str,
    ) -> Result<Option<Run>, CaptainError> {
        // One still waiting for its turn to start gets it with its first message.
        let there = |r: &Run| r.state.is_live() || r.state == RunState::Queued;
        let Some(run) = self.newest(task_id, role)?.filter(there) else {
            return Ok(None);
        };
        let rc = self.rt.run_control();
        rc.send_to_run(&run.id, note, Origin::System).await?;
        Ok(Some(run))
    }

    fn newest(&self, task_id: &str, role: RunRole) -> Result<Option<Run>, CaptainError> {
        let list = RunListParams {
            task_id: Some(task_id.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        };
        let runs = self.store.query(|c| c.run_list(&list))?.items;
        Ok(runs
            .into_iter()
            .find(|r| r.role == role && r.trial_id.is_none()))
    }

    /// The task's newest run of `role`, once it has stopped: finished tasks stop it when the task
    /// becomes done, the same moment the merge is tried, and a session can't be reopened while live.
    async fn stopped(&self, task_id: &str, role: RunRole) -> Result<Option<Run>, CaptainError> {
        let newest = || self.newest(task_id, role);
        let end = tokio::time::Instant::now() + self.stop_wait;
        let mut run = newest()?;
        while run.as_ref().is_some_and(|r| r.state.is_live()) && tokio::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(200)).await;
            run = newest()?;
        }
        Ok(run.filter(|r| !r.state.is_live()))
    }
}

/// What an agent does once it solved a conflict. "Run the task's checks again" had one walk through
/// its page and the other task's feature in the browser for a conflict of two import lines: 1.2
/// minutes for the solution and all tests, 11 more for the browser (real use, 12/25).
pub(super) fn after_conflict(id: &str) -> String {
    format!(
        "Then check only what the merge could have broken: what you showed before it still counts, so do not go through the whole task again. Run the repository's own tests and build once, and look again only at what the conflicted files decide (for a page: open it once, at that place; when the tests show it, not at all). The work you merged in was checked where it was made: do not try it out here. Log that as evidence with the files you solved, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
    )
}

/// Everything logged on a task ("note: …", "evidence: …"), oldest first.
pub(crate) fn logged(store: &Store, task_id: &str) -> Result<Vec<String>, CaptainError> {
    let past = store.query(|c| c.task_past(task_id))?;
    let logged = past.into_iter().filter(|i| i.kind == "task.logged");
    Ok(logged.map(|i| i.text).collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testkit::{FakeRuns, RunCall, create, live_run, runtime_with, set_intent, store};

    #[tokio::test]
    async fn a_leader_the_scheduler_started_first_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[]);
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let tree = create(&st, json!({"title": "tree"}));
        create(&st, json!({"title": "kid", "parentId": tree.id}));
        let leader = live_run(&st, Some(&tree.id), RunRole::Leader);
        let back = SendBack {
            rt: &rt,
            store: &st,
            stop_wait: Duration::ZERO,
        };
        let run = back.again(&tree, "it conflicts with main").await.unwrap();
        assert_eq!(run.id, leader.id);
        let told = RunCall::Send(leader.id, "it conflicts with main".into());
        assert_eq!(runs.calls().last(), Some(&told));
    }

    #[tokio::test]
    async fn a_task_reopened_meanwhile_is_not_reopened_again_and_its_agent_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_with(dir.path(), &[]);
        let st = store(&rt);
        let runs = FakeRuns::new(&st);
        rt.plug_run_control(Arc::clone(&runs) as _).unwrap();
        let task = create(&st, json!({"title": "task"}));
        let read = set_intent(&st, &task.id, TaskIntent::Done);
        let reopened = set_intent(&st, &task.id, TaskIntent::Todo);
        let worker = live_run(&st, Some(&task.id), RunRole::Worker);
        let back = SendBack {
            rt: &rt,
            store: &st,
            stop_wait: Duration::ZERO,
        };
        let run = back
            .send(&read, "log".into(), "it conflicts with main")
            .await
            .unwrap();
        assert_eq!(run.id, worker.id);
        let told = RunCall::Send(worker.id, "it conflicts with main".into());
        assert_eq!(runs.calls(), vec![told]);
        let now = st.query(|c| c.task_get(&task.id)).unwrap().task.task;
        assert_eq!(now.version, reopened.version);
    }
}
