//! Needs-you asks for a task repository outside the workspace: one ask per task and path, and
//! what the person's answer does.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::tasks::UpdateParams;
use captain_core::{AskKind, AskListParams, AskState, CreateAskParams, Task, TaskPatch};
use captain_protocol::CaptainError;

use super::super::repo_asks;
use super::Tasks;
use crate::caller::Caller;
use crate::domain::{Call, CallOptions};
use crate::run_control::short_id;

impl Tasks {
    /// One open ask per task and path: an agent that retries does not stack them.
    pub(super) fn ask_for_repo(
        &self,
        caller: &Caller,
        task: &Task,
        real: &Path,
    ) -> Result<String, CaptainError> {
        let repo = real.display().to_string();
        let open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                task_id: Some(task.id.clone()),
                ..AskListParams::default()
            })
        })?;
        if let Some(a) = open
            .iter()
            .find(|a| repo_asks::parse(a).is_some_and(|r| r.repo == repo && r.task_id == task.id))
        {
            return Ok(a.id.clone());
        }
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            body: repo_asks::body(
                caller,
                &task.id,
                &task.title,
                real,
                self.worktrees.workspace(),
            ),
            task_id: Some(task.id.clone()),
            run_id: None,
            kind: Some(AskKind::Permission),
            route_to: Some("user".into()),
            request_id: None,
        };
        Ok(self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?
            .ask
            .id)
    }

    /// The person answered a repo ask: Allow sets the repo as the person; either way the agent
    /// that asked is told.
    pub(super) async fn on_repo_answer(&self, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        let Some(r) = repo_asks::parse(&ask) else {
            return Ok(());
        };
        let allowed = ask.answer.as_deref() == Some("allow");
        let outcome = if allowed {
            let task = self.store.query(|c| c.task_get(&r.task_id))?.task.task;
            let p = UpdateParams {
                id: task.id.clone(),
                expect_version: task.version,
                patch: TaskPatch {
                    repo: Some(Some(r.repo.clone())),
                    ..TaskPatch::default()
                },
            };
            let call = Call {
                caller: Caller::user(),
                opts: CallOptions::default(),
                cancel: tokio_util::sync::CancellationToken::new(),
                rt: Arc::clone(&self.rt),
            };
            match self.update(p, &call).await {
                Ok(_) => format!(
                    "The user allowed it: task {} now works in {}.",
                    short_id(&r.task_id),
                    r.repo
                ),
                Err(e) => {
                    tracing::warn!(ask = ask_id, error = %e, "could not set an allowed repo");
                    format!(
                        "The user allowed it, but setting it failed: {}",
                        e.body.message
                    )
                }
            }
        } else {
            format!(
                "The user did not allow it: task {} is unchanged.",
                short_id(&r.task_id)
            )
        };
        let text = format!(
            "[Quoll] Your request to work in {} (ask {}): {outcome}",
            r.repo,
            short_id(&ask.id)
        );
        let rc = self.rt.run_control();
        let told = if r.by == "captain" {
            rc.notify_captain(&text).await
        } else if let Some(run) = r.by.strip_prefix("run:") {
            rc.send_to_run(run, &text, Origin::System).await.map(|_| ())
        } else {
            Ok(())
        };
        if let Err(e) = told {
            tracing::warn!(ask = ask_id, error = %e, "could not tell the agent about its repo ask");
        }
        Ok(())
    }
}
