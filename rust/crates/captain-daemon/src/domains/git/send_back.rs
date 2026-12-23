//! A finished task goes back to its agent: its branch does not merge, or no longer passes its
//! checks once merged. Used for a subtask and its parent's branch (`integration.rs`), and for a
//! tree and the default branch (`ship/landing.rs`).

use std::sync::Arc;
use std::time::Duration;

use captain_core::domains::tasks::{HistoryParams, LogParams, TaskPatch, UpdateParams};
use captain_core::{Run, RunListParams, RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;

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
        let reopen = UpdateParams {
            id: task.id.clone(),
            expect_version: task.version,
            patch: TaskPatch {
                intent: Some(TaskIntent::Todo),
                ..TaskPatch::default()
            },
        };
        if task.intent != TaskIntent::Todo {
            self.store
                .command_as("system", |c, ctx| c.task_update(ctx, &reopen))?;
        }

        let prev = self.stopped(&task.id, role).await?;
        let (model, effort) = crate::domains::tasks::inherit::model_and_effort(self.store, task)?;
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
                    tracing::warn!(task = task.id, run = prev.id, error = %e, "could not resume the agent; starting a fresh one");
                }
            }
        }
        let brief = self.store.query(|c| c.task_brief(&task.id))?.brief;
        let mut req = base;
        req.brief = format!("{brief}\n\n{note}");
        rc.start_run(req, "system").await
    }

    /// The task's newest run of `role`, once it has stopped: finished tasks stop it when the task
    /// becomes done, the same moment the merge is tried, and a session can't be reopened while live.
    async fn stopped(&self, task_id: &str, role: RunRole) -> Result<Option<Run>, CaptainError> {
        let newest = || -> Result<Option<Run>, CaptainError> {
            Ok(self
                .store
                .query(|c| {
                    c.run_list(&RunListParams {
                        task_id: Some(task_id.to_owned()),
                        limit: Some(50),
                        ..RunListParams::default()
                    })
                })?
                .items
                .into_iter()
                .find(|r| r.role == role && r.trial_id.is_none()))
        };
        let end = tokio::time::Instant::now() + self.stop_wait;
        let mut run = newest()?;
        while run.as_ref().is_some_and(|r| r.state.is_live()) && tokio::time::Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(200)).await;
            run = newest()?;
        }
        Ok(run.filter(|r| !r.state.is_live()))
    }
}

/// Everything logged on a task ("note: …", "evidence: …"), oldest first. All pages: a busy task's
/// first page ends before what was logged last.
pub(crate) fn logged(store: &Store, task_id: &str) -> Result<Vec<String>, CaptainError> {
    let mut out = Vec::new();
    let mut cursor = None;
    loop {
        let page = store.query(|c| {
            c.task_history(&HistoryParams {
                id: task_id.to_owned(),
                limit: Some(500),
                cursor: cursor.clone(),
            })
        })?;
        let texts = page.items.into_iter().filter(|i| i.kind == "task.logged");
        out.extend(texts.map(|i| i.text));
        cursor = page.next_cursor;
        if cursor.is_none() {
            return Ok(out);
        }
    }
}
