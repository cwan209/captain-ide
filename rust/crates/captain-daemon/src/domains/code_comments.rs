//! Comments on a task's diff (`comment.review`, protocol 1.42; Luke 12/22: "can I comment in the
//! diff?"). The person writes several while reading; they reach the agent that does the task as one
//! message, and it answers in each thread. A finished task goes back to todo for it, as writing to
//! its agent with "reopen and send" does; a later reply in a thread is only a question
//! (`plans/comments.rs` sends those).

use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{
    CommentThread, Core, ReviewParams, ReviewResult, Run, RunRole, Task, TaskIntent, TaskPhase,
};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde::Serialize;

use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

/// Lines of a commented block the message repeats; the agent has the file.
const QUOTE_LINES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum To {
    Agent,
    NextRun,
    Captain,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewOut {
    threads: Vec<CommentThread>,
    to: To,
    run_id: Option<String>,
    reopened: bool,
}

/// What the write under the store lock leaves to do.
struct Written {
    threads: Vec<CommentThread>,
    task: Task,
    agent: Option<Run>,
    reopened: bool,
    /// An idempotent repeat: the first call sent it.
    replayed: bool,
}

#[derive(Debug)]
pub struct CodeComments {
    rt: Arc<Runtime>,
    store: Arc<Store>,
}

/// The agent that does this task: the leader of one with subtasks, else its worker. Its run may
/// have ended. Where a version was picked from an eval and nobody went on with it since, the agent of
/// that version. `None`: none yet, or only versions nobody picked, which cannot be written to.
pub fn agent(core: &Core, task_id: &str) -> Result<Option<Run>, CaptainError> {
    let node = core.task_get(task_id)?.task;
    for id in [&node.current_run_id, &node.task.leader_run_id]
        .into_iter()
        .flatten()
    {
        let run = core.run_get(id)?.run;
        if matches!(run.role, RunRole::Worker | RunRole::Leader) && run.trial_id.is_none() {
            return Ok(Some(run));
        }
    }
    (node.task.picked_run_id.as_ref())
        .map(|id| Ok(core.run_get(id)?.run))
        .transpose()
}

/// What the agent reads. `replies`: further words in threads it has seen.
#[must_use]
pub fn message(task: &Task, said: &[(CommentThread, &str)], replies: bool) -> String {
    let name = format!("\"{}\" ({})", task.title, short_id(&task.id));
    let mut out = vec![if replies {
        format!("[code comments] The person replied to comments on the diff of {name}:")
    } else {
        format!(
            "[code comments] The person read the diff of {name} and left {} comment(s):",
            said.len()
        )
    }];
    for (t, body) in said {
        let at = t.code.as_ref().map(ToString::to_string).unwrap_or_default();
        out.push(String::new());
        out.push(format!("• {} on {at}:", short_id(&t.id)));
        let mut lines = t.quote.lines();
        out.extend(lines.by_ref().take(QUOTE_LINES).map(|l| format!("  > {l}")));
        if lines.next().is_some() {
            out.push("  > …".into());
        }
        out.push(format!("  {}", body.replace('\n', "\n  ")));
    }
    out.push(String::new());
    out.push(
        "Line numbers are those of the diff they read: go by the quoted lines if the code moved. \
         For each comment, change the code if it asks for that and commit, then answer in its thread, \
         in the comment's language, with what you did (capi comment reply <id> --body \"...\") and \
         resolve it (capi comment resolve <id>). Answer a question with a reply only. If you disagree \
         or need more, say so in the reply and leave the thread open."
            .to_owned(),
    );
    out.join("\n")
}

/// What was said, for the task's record: its verifier checks these too.
fn words(threads: &[CommentThread]) -> String {
    let line = |t: &CommentThread| {
        let at = t.code.as_ref().map(ToString::to_string).unwrap_or_default();
        let body = t.comments.first().map_or("", |c| c.body.as_str());
        format!("comment on {at}: {body}")
    };
    threads.iter().map(line).collect::<Vec<_>>().join("\n")
}

impl CodeComments {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self { rt, store })
    }

    /// Threads and reopening under one lock: a scheduler that sees the task in todo also finds the
    /// comments in its brief.
    fn write(&self, p: &ReviewParams, call: &Call) -> Result<Written, CaptainError> {
        let mut rest = None;
        let done: ReviewResult = self.store.command(call, |c, ctx| {
            let task = c.task_get(&p.task_id)?.task.task;
            let agent = agent(c, &task.id)?;
            if task.intent == TaskIntent::Blocked
                && !agent.as_ref().is_some_and(|r| r.state.is_live())
            {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!("task {} is paused: no agent would read the comments", task.id),
                )
                .with_hint("resume the task first, then send them"));
            }
            let mut out = c.comment_review(ctx, p)?;
            let settled = matches!(
                task.intent,
                TaskIntent::Done | TaskIntent::Cancelled | TaskIntent::Verify
            );
            let mut reopened = false;
            if settled && task.phase == TaskPhase::Approved && !out.replayed {
                let mut ctx = ctx.clone();
                ctx.idempotency_key = None;
                let up = UpdateParams {
                    id: task.id.clone(),
                    expect_version: task.version,
                    patch: TaskPatch {
                        intent: Some(TaskIntent::Todo),
                        ..TaskPatch::default()
                    },
                };
                match c.task_update(&ctx, &up) {
                    Ok(u) => {
                        out.events.extend(u.events);
                        reopened = true;
                    }
                    // The comments are written: they still go out, and the result says it stayed.
                    Err(err) => {
                        tracing::warn!(task = task.id, error = %err, "could not reopen for comments");
                    }
                }
            }
            rest = Some((task, agent, reopened, out.replayed));
            Ok(out)
        })?;
        let (task, agent, reopened, replayed) = rest.ok_or_else(|| {
            CaptainError::new(ErrorCode::Internal, "comment.review: nothing was written")
        })?;
        Ok(Written {
            threads: done.threads,
            task,
            agent,
            reopened,
            replayed,
        })
    }

    async fn review(&self, p: ReviewParams, call: &Call) -> Result<ReviewOut, CaptainError> {
        let w = self.write(&p, call)?;
        let mut to = if w.agent.is_some() {
            To::Agent
        } else {
            To::NextRun
        };
        if let Some(run) = &w.agent
            && !w.replayed
        {
            let said: Vec<(CommentThread, &str)> = w
                .threads
                .iter()
                .cloned()
                .zip(p.comments.iter().map(|c| c.body.as_str()))
                .collect();
            let text = message(&w.task, &said, false);
            let origin = if call.caller.kind == Role::User {
                Origin::User
            } else {
                Origin::Agent
            };
            let rc = self.rt.run_control();
            let words = words(&w.threads);
            if let Err(err) = rc.write_to_agent(&run.id, &text, &words, origin).await {
                tracing::warn!(run = run.id, error = %err, "could not send code comments");
                rc.relay_to_captain(&text).await?;
                to = To::Captain;
            }
        }
        Ok(ReviewOut {
            threads: w.threads,
            to,
            run_id: w.agent.filter(|_| to == To::Agent).map(|r| r.id),
            reopened: w.reopened,
        })
    }
}

impl Domain for CodeComments {
    fn name(&self) -> &'static str {
        "code-comments"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.method("comment.review", move |p: ReviewParams, call: Call| {
            let me = Arc::clone(&self);
            async move { me.review(p, &call).await }
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "code_comments_tests.rs"]
mod tests;
