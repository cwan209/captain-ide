//! An agent reads its task once, at the start. When the task's done-when lines or brief change
//! while it works, it is told: it went on by the old text and learned of the new one only from a
//! failed check (exploratory test 12/23). A tree's leader is told too: its subtasks were finished
//! by the old goal, and only the check of the whole tree said so. `reworded-heard.json` says which changes were dealt with:
//! the next daemon tells what this one did not get to (C17).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{AskKind, AskListParams, AskState, Core, Run, RunRole, RunState, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use crate::domains::heard::{agents_are_back, since};
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::short_id;

/// Lines of a table are changed one after another: one message for all of them.
const DEFAULT_WAIT_MS: u64 = 8000;
pub(super) const START_POLL: Duration = Duration::from_millis(200);

/// One change of a task's text.
#[derive(Debug, Clone, Default)]
pub(super) struct Change {
    pub(super) task: String,
    /// Who made it, and when.
    actor: String,
    pub(super) at: String,
    done_when: bool,
    brief: bool,
    /// Its plan was written again: the decisions in it hold for the whole tree (`redecided.rs`).
    pub(super) plan: bool,
    /// Its events.
    pub(super) seqs: Vec<u64>,
}

/// Changes not told yet, by task, with how many came in.
#[derive(Debug, Default)]
pub(super) struct Untold(Mutex<HashMap<String, (Change, u64)>>);

impl Untold {
    fn lock(&self) -> OwnGuard<'_, HashMap<String, (Change, u64)>> {
        own_lock::lock(&self.0)
    }

    fn add(&self, c: Change) -> u64 {
        let mut all = self.lock();
        let (sum, n) = all.entry(c.task.clone()).or_default();
        let (done_when, brief) = (sum.done_when || c.done_when, sum.brief || c.brief);
        let plan = sum.plan || c.plan;
        let seqs = [std::mem::take(&mut sum.seqs), c.seqs.clone()].concat();
        *sum = Change {
            done_when,
            brief,
            plan,
            seqs,
            ..c
        };
        *n += 1;
        *n
    }

    /// The sum of the changes, unless another came in after the `n`th.
    fn take(&self, task: &str, n: u64) -> Option<Change> {
        let mut all = self.lock();
        if all.get(task)?.1 != n {
            return None;
        }
        all.remove(task).map(|(c, _)| c)
    }
}

fn changes(batch: &Committed) -> Vec<Change> {
    let text = |j: &Value, k: &str| {
        j.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    batch
        .0
        .iter()
        .filter(|e| e.entity == "task")
        .filter_map(|e| {
            let plan = match text(&e.json, "type").as_str() {
                "task.updated" => false,
                "plan.prose_set" => true,
                _ => return None,
            };
            let after = e.json.pointer("/payload/after");
            let has = |k: &str| after.is_some_and(|a| a.get(k).is_some());
            let c = Change {
                task: e.entity_id.clone(),
                actor: text(&e.json, "actor"),
                at: text(&e.json, "ts"),
                done_when: has("acceptance"),
                brief: has("brief"),
                plan,
                seqs: vec![e.seq],
            };
            (c.done_when || c.brief || c.plan).then_some(c)
        })
        .collect()
}

impl Tasks {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn on_reworded(self: &Arc<Self>, batch: &Committed) {
        for c in changes(batch) {
            for seq in &c.seqs {
                self.reworded.begin(*seq);
            }
            self.tell_later(c);
        }
    }

    /// Tells what the last daemon did not get to.
    pub(super) fn catch_up_reworded(self: &Arc<Self>) -> Result<(), CaptainError> {
        let head = self.store.query(Core::last_seq)?;
        let missed = match self.reworded.before {
            Some(mark) => changes(&since(&self.store, mark, "task")?),
            // The first start with this mark: nobody knows what became of older ones.
            None => Vec::new(),
        };
        for seq in missed.iter().flat_map(|c| &c.seqs) {
            self.reworded.begin(*seq);
        }
        self.reworded.saved(u64::try_from(head).unwrap_or(0));
        if missed.is_empty() {
            return Ok(());
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if agents_are_back(&me.rt, &me.store).await {
                for c in missed {
                    me.tell_later(c);
                }
            }
        });
        Ok(())
    }

    fn tell_later(self: &Arc<Self>, c: Change) {
        let wait = self
            .rt
            .config
            .test_ms("CAPTAIN_TEST_COMMENT_BATCH_MS")
            .unwrap_or(DEFAULT_WAIT_MS);
        let task = c.task.clone();
        let n = self.untold.add(c);
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(wait)).await;
            // An agent that is on its way read the old text, and cannot hear anything yet. It was told
            // nothing, and worked by that (exploratory test, 12/26).
            while me.rt.run_control().is_preparing(&task) && !me.rt.shutdown.is_cancelled() {
                tokio::time::sleep(START_POLL).await;
            }
            let Some(c) = me.untold.take(&task, n) else {
                return;
            };
            let told = match me.tell_redecided(&c).await {
                Ok(()) if c.done_when || c.brief => me.tell_agent(&c).await,
                told => told,
            };
            if let Err(e) = told {
                tracing::warn!(task, error = %e, "could not tell an agent its task changed");
            }
            // While the daemon stops, the agent may not have got it: the next one tells it.
            if !me.rt.shutdown.is_cancelled() {
                for seq in &c.seqs {
                    me.reworded.saved(*seq);
                }
            }
        });
    }

    async fn tell_agent(&self, c: &Change) -> Result<(), CaptainError> {
        let Some((run, in_review)) = self.agent_on_old_text(c)? else {
            return Ok(());
        };
        let id = short_id(&c.task);
        let what = match (c.done_when, c.brief) {
            (true, true) => "brief and done-when lines",
            (true, false) => "done-when lines",
            _ => "brief",
        };
        let whose = if run.task_id.as_deref() == Some(c.task.as_str()) {
            "your task"
        } else {
            "the task in your tree"
        };
        let read = format!(
            "[capi] The {what} of {whose} {id} changed while you were working. Read it again (`capi task brief {id}`)"
        );
        let text = if run.role == RunRole::Worker {
            format!(
                "{read} and go by the new text: that is what your work is checked against. Keep what still fits."
            )
        } else if in_review {
            format!(
                "{read}. Your plan is with the person, who may have made this change while reading it: leave the plan as it is until they answer, then go by the new text."
            )
        } else {
            format!(
                "{read} and compare its subtasks with the new text: that is what the finished work is checked against. Change, add or cancel the subtasks that no longer fit, and keep the rest."
            )
        };
        self.rt
            .run_control()
            .send_to_run(&run.id, &text, Origin::System)
            .await
            .map(|_| ())
    }

    /// Whoever works by the text that changed ([`agent_of`]), when it started before the change and
    /// did not make it itself, and whether its plan waits for the person. Once the task is handed
    /// over the check reads the new text (verify/service/reworded.rs).
    fn agent_on_old_text(&self, c: &Change) -> Result<Option<(Run, bool)>, CaptainError> {
        let briefed = self.rt.run_control().briefed_again_at(&c.task);
        self.store.query(|core| {
            if core.task_get(&c.task)?.task.task.intent != TaskIntent::Todo {
                return Ok(None);
            }
            let Some((live, runs)) = agent_of(core, &c.task)? else {
                return Ok(None);
            };
            // A run that a restart carried on knows what the runs before it read and did.
            let mut part = Some(&live);
            let mut on_old_text = false;
            while let Some(r) = part {
                if c.actor == format!("run:{}", r.id) {
                    return Ok(None);
                }
                // The newest start read the task's text before its run was recorded.
                let read = briefed.as_ref().filter(|b| r.created_at >= **b);
                on_old_text |= *read.unwrap_or(&r.created_at) < c.at;
                // The task was opened again after the change, and this run got the new brief.
                if read.is_some_and(|b| *b >= c.at) {
                    break;
                }
                let before = r.resumed_from.as_deref();
                part = runs.iter().find(|o| Some(o.id.as_str()) == before);
            }
            if !on_old_text {
                return Ok(None);
            }
            let asks = core.ask_all(&AskListParams {
                state: Some(AskState::Open),
                task_id: live.task_id.clone(),
                ..AskListParams::default()
            })?;
            let in_review = asks.iter().any(|a| a.kind == AskKind::PlanReview);
            Ok(Some((live, in_review)))
        })
    }
}

/// The live worker of `task`, else its leader, else, for a task with subtasks, the leader of the
/// tree it is in; with every run of that agent's task.
fn agent_of(core: &Core, task: &str) -> Result<Option<(Run, Vec<Run>)>, CaptainError> {
    let nodes = core.task_nodes()?;
    let split = nodes
        .values()
        .any(|n| n.task.parent_id.as_deref() == Some(task) && n.task.archived_at.is_none());
    let mut at = Some(task);
    while let Some(id) = at {
        let runs = core.run_list(&RunListParams {
            task_id: Some(id.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        })?;
        let live_as = |role| {
            runs.items.iter().find(|r| {
                r.role == role
                    && r.trial_id.is_none()
                    && (r.state.is_live() || r.state == RunState::Queued)
            })
        };
        let worker = (id == task).then(|| live_as(RunRole::Worker)).flatten();
        if let Some(run) = worker.or_else(|| live_as(RunRole::Leader)) {
            return Ok(Some((run.clone(), runs.items.clone())));
        }
        at = nodes
            .get(id)
            .filter(|_| split)
            .and_then(|n| n.task.parent_id.as_deref());
    }
    Ok(None)
}

#[cfg(test)]
#[path = "reworded_tests.rs"]
mod tests;
