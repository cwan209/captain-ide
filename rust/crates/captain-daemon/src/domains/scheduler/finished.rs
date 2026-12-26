//! A worker whose task is done or cancelled has nothing left to do, but Claude sits idle at its
//! prompt for good (Mac mini, 12/16): stop it, whoever finished the task. Its session stays on
//! disk, so reopening the task can resume it. Leaders and verifiers have their own lifecycles.
//!
//! A task the person marks blocked is paused (#663): `capi run stop` alone did not hold a tree,
//! since its other leaves and its leader kept starting. Every worker and leader in its subtree
//! stops, nothing below it starts (core holds its leaves back), and setting it back to todo
//! resumes the tree. Cancelling a task, by anyone, stops its subtree the same way: below it there
//! is nothing left to do either.

pub(super) mod last_words;

use std::sync::{Arc, Mutex, PoisonError};

use captain_core::domains::asks::DismissParams;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::TaskTreeParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, RunRole, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::events::Committed;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug)]
pub struct FinishedTasks {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    sub: Mutex<Option<Subscription>>,
}

impl FinishedTasks {
    /// Stops every live worker and leader in `task_id`'s subtree: the person paused it, or said that
    /// it is done. Then only what is still open below it is left to stop.
    async fn pause(&self, task_id: &str) -> Result<(), CaptainError> {
        let runs = self.store.query(|c| {
            let done = c.task_row(task_id)?.intent == TaskIntent::Done;
            let ids: Vec<String> = c
                .task_tree(&TaskTreeParams {
                    root_id: Some(task_id.to_owned()),
                    ..TaskTreeParams::default()
                })?
                .nodes
                .into_iter()
                .filter(|n| !done || !super::leaders::finished(n.task.intent))
                .map(|n| n.task.id)
                .collect();
            let mut runs = Vec::new();
            for id in ids {
                runs.extend(
                    c.run_list(&RunListParams {
                        task_id: Some(id),
                        limit: Some(50),
                        ..RunListParams::default()
                    })?
                    .items,
                );
            }
            Ok(runs)
        })?;
        let runs = runs.iter().filter(|r| {
            matches!(r.role, RunRole::Worker | RunRole::Leader)
                && r.trial_id.is_none()
                && (r.state.is_live() || r.state == captain_core::RunState::Queued)
        });
        // Together: each may take seconds to end, and one after the other the last of them worked
        // on, handed its work over and got it checked in a paused tree (12/23).
        futures_util::future::join_all(runs.map(async |run| {
            let opts = crate::run_control::StopOptions::default();
            match self.rt.run_control().stop_run(&run.id, opts).await {
                Ok(_) => tracing::info!(task = task_id, run = run.id, "paused: run stopped"),
                Err(err) => {
                    tracing::warn!(run = run.id, error = %err, "could not stop a paused run");
                }
            }
        }))
        .await;
        Ok(())
    }

    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            sub: Mutex::new(None),
        })
    }

    /// A finished task's leftover stuck, `verify_fail` and interrupted asks have nothing left to
    /// ask (Mac mini 12/16: they stayed open in Needs you). So do questions agents asked about it:
    /// their asker has stopped and the work is over (#177: a leader's questions outlived its done
    /// tree). Questions from the person's side (Captain, the person) are left on record. When a
    /// top-level task finishes, the asks of its whole tree go too.
    fn close_asks(&self, task_id: &str) -> Result<(), CaptainError> {
        let ids: Vec<String> = self.store.query(|c| {
            let Ok(task) = c.task_get(task_id) else {
                // Gone already: its own asks are all there is to close.
                return Ok(vec![task_id.to_owned()]);
            };
            if task.task.task.parent_id.is_some() {
                return Ok(vec![task.task.task.id]);
            }
            Ok(c.task_tree(&TaskTreeParams {
                root_id: Some(task.task.task.id),
                include_archived: Some(true),
                ..TaskTreeParams::default()
            })?
            .nodes
            .into_iter()
            .map(|n| n.task.id)
            .collect())
        })?;
        let done = |c: &captain_core::Core, id: &str| {
            c.task_row(id).is_ok_and(|t| t.intent == TaskIntent::Done)
        };
        for id in ids {
            let done = self.store.query(|c| Ok(done(c, &id)))?;
            let open = self.store.query(|c| {
                c.ask_all(&AskListParams {
                    task_id: Some(id.clone()),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })?;
            let own = id == task_id;
            for ask in open
                .into_iter()
                .filter(|a| closes_with_task(a, own))
                // Asked beside the work: the answer can still change what was made (Luke's goal,
                // 12/24: less switching back and forth).
                .filter(|a| !(done && a.goes_on_with.is_some()))
            {
                let p = DismissParams {
                    id: ask.id.clone(),
                    reason: Some("its task is finished".into()),
                };
                if let Err(err) = self
                    .store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
                {
                    tracing::warn!(ask = ask.id, error = %err, "could not close an ask of a finished task");
                }
            }
        }
        Ok(())
    }

    /// A finished task went back to work: the read-only session answering about it ends, so the
    /// scheduler or the person's message starts one that can work.
    async fn end_follow_ups(&self, task_id: &str) -> Result<(), CaptainError> {
        let runs = self.store.query(|c| {
            c.run_list(&RunListParams {
                task_id: Some(task_id.to_owned()),
                live: Some(true),
                limit: Some(50),
                ..RunListParams::default()
            })
        })?;
        for run in runs.items {
            if self.rt.run_control().is_follow_up(&run.id) {
                let opts = crate::run_control::StopOptions {
                    finished: true,
                    ..Default::default()
                };
                self.rt.run_control().stop_run(&run.id, opts).await?;
            }
        }
        Ok(())
    }

    async fn stop_workers(&self, task_id: &str) -> Result<(), CaptainError> {
        let runs = self.store.query(|c| {
            c.run_list(&RunListParams {
                task_id: Some(task_id.to_owned()),
                limit: Some(50),
                ..RunListParams::default()
            })
        })?;
        for run in runs
            .items
            .into_iter()
            // Queued too: one resumed after a restart waits its turn, and would start for nothing.
            .filter(|r| r.role == RunRole::Worker)
            // An eval compares models on finished tasks too: stopped here, a version read as failed.
            // One whose task is cancelled is stopped as a whole, by the trials domain.
            .filter(|r| r.trial_id.is_none())
            .filter(|r| r.state.is_live() || r.state == captain_core::RunState::Queued)
            // The person may have written to the task the moment it finished.
            .filter(|r| !self.rt.run_control().is_follow_up(&r.id))
        {
            if !last_words::said(&self.rt, &self.store, task_id, &run.id).await {
                continue;
            }
            // Their job is over: ending them is a normal exit, not a kill (#103 Mac mini).
            let opts = crate::run_control::StopOptions {
                finished: true,
                ..Default::default()
            };
            match self.rt.run_control().stop_run(&run.id, opts).await {
                Ok(_) => tracing::info!(
                    task = task_id,
                    run = run.id,
                    "stopped the worker of a finished task"
                ),
                Err(err) => {
                    tracing::warn!(run = run.id, error = %err, "could not stop a finished task's worker");
                }
            }
        }
        Ok(())
    }
}

/// Which open asks a finished task takes with it. Below a finished root only agents' questions and
/// `verify_fail` go: a subtask's stuck or permission ask may still be live work the person must see.
fn closes_with_task(ask: &Ask, own: bool) -> bool {
    let agent_question = ask.kind == AskKind::Question && ask.author.starts_with("run:");
    if own {
        agent_question
            || matches!(
                ask.kind,
                AskKind::Stuck | AskKind::VerifyFail | AskKind::Interrupted
            )
    } else {
        agent_question || ask.kind == AskKind::VerifyFail
    }
}

/// Tasks a batch moved into done or cancelled.
pub(crate) fn finished_tasks(batch: &Committed) -> Vec<String> {
    moved_into(batch, &["done", "cancelled"], false)
}

/// Tasks whose subtree must stop: the person (not the daemon, not an agent) moved them into
/// blocked or done, or anyone cancelled them. Marked done with open subtasks, those worked on, and
/// nobody delivered or named what they made (exploratory TQ49, 12/23).
fn paused_tasks(batch: &Committed) -> Vec<String> {
    let mut ids = moved_into(batch, &["blocked", "done"], true);
    ids.extend(moved_into(batch, &["cancelled"], false));
    ids
}

/// Finished tasks a batch moved back to work.
fn reopened_tasks(batch: &Committed) -> Vec<String> {
    let was_finished = |e: &&crate::events::PublishedEvent| {
        matches!(
            e.json["payload"]["before"]["intent"].as_str(),
            Some("done" | "cancelled")
        )
    };
    let ids = moved_into(batch, &["todo"], false);
    batch
        .0
        .iter()
        .filter(was_finished)
        .map(|e| e.entity_id.clone())
        .filter(|id| ids.contains(id))
        .collect()
}

pub(super) fn moved_into(batch: &Committed, into: &[&str], by_person: bool) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| e.json.get("type").and_then(Value::as_str) == Some("task.updated"))
        .filter(|e| {
            let actor = e
                .json
                .get("actor")
                .and_then(Value::as_str)
                .unwrap_or("system");
            !by_person || (actor != "system" && !actor.starts_with("run:"))
        })
        .filter(|e| {
            let intent = |side: &str| {
                e.json
                    .get("payload")
                    .and_then(|p| p.get(side))
                    .and_then(|s| s.get("intent"))
                    .and_then(Value::as_str)
            };
            let after = intent("after");
            after.is_some_and(|a| into.contains(&a)) && intent("before") != after
        })
        .map(|e| e.entity_id.clone())
        .collect()
}

impl Domain for FinishedTasks {
    fn name(&self) -> &'static str {
        "finished"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let sub = self.rt.bus.on(move |b: &Committed| {
            let ids = finished_tasks(b);
            let paused = paused_tasks(b);
            let reopened = reopened_tasks(b);
            if ids.is_empty() && paused.is_empty() && reopened.is_empty() {
                return;
            }
            let me = Arc::clone(&me);
            tokio::spawn(async move {
                for id in &ids {
                    if let Err(err) = me.close_asks(id) {
                        tracing::warn!(task = id, error = %err, "could not close the asks of a finished task");
                    }
                }
                // Together: one may still be writing its result.
                futures_util::future::join_all(ids.iter().map(async |id| {
                    if let Err(err) = me.stop_workers(id).await {
                        tracing::warn!(task = id, error = %err, "could not stop the workers of a finished task");
                    }
                }))
                .await;
                for id in reopened {
                    if let Err(err) = me.end_follow_ups(&id).await {
                        tracing::warn!(task = id, error = %err, "could not end a follow-up of a reopened task");
                    }
                }
                // After the finished loop: a cancelled task's own worker ends as finished, not killed.
                for id in paused {
                    if let Err(err) = me.pause(&id).await {
                        tracing::warn!(task = id, error = %err, "could not pause a task");
                    }
                }
            });
        });
        *self.sub.lock().unwrap_or_else(PoisonError::into_inner) = Some(sub);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        Box::pin(async {})
    }
}
