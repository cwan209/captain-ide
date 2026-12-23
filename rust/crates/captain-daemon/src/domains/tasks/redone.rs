//! A task that waits for another starts once that one is done. When the first is then opened again
//! (the person wants CSV, not JSON), the second went on by the old result and landed it without a
//! word (exploratory TQ37, 12/23). Its agent is told when the first is opened again, and once more
//! when it is done, with the branch that has the new work. What a finished task was built on is for
//! the tree's leader: its news says so (scheduler/leaders/reopened.rs).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Core, Run, RunRole, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use crate::domains::git::worktrees::branch_of;
use crate::events::Committed;
use crate::run_control::short_id;

/// A task that others may build on, opened again or done.
#[derive(Debug)]
struct Turn {
    task: String,
    /// Who did it, and when.
    actor: String,
    at: String,
    done: bool,
}

fn turns(batch: &Committed) -> Vec<Turn> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_owned();
    batch
        .0
        .iter()
        .filter(|e| e.entity == "task" && text(e.json.get("type")) == "task.updated")
        .filter_map(|e| {
            let intent = |side: &str| text(e.json.pointer(&format!("/payload/{side}/intent")));
            let done = match (intent("before").as_str(), intent("after").as_str()) {
                ("done", "todo") => false,
                (before, "done") if before != "done" => true,
                _ => return None,
            };
            Some(Turn {
                task: e.entity_id.clone(),
                actor: text(e.json.get("actor")),
                at: text(e.json.get("ts")),
                done,
            })
        })
        .collect()
}

impl Tasks {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn on_redone(self: &Arc<Self>, batch: &Committed) {
        let turns = turns(batch);
        if turns.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            for t in turns {
                if let Err(e) = me.tell_who_builds_on(&t).await {
                    tracing::warn!(task = t.task, error = %e, "could not tell who builds on a task");
                }
            }
        });
    }

    async fn tell_who_builds_on(&self, t: &Turn) -> Result<(), CaptainError> {
        let (title, runs) = self.store.query(|c| builders(c, t))?;
        if runs.is_empty() {
            return Ok(());
        }
        let id = short_id(&t.task);
        let text = if t.done {
            format!(
                "[captain] Task {id} \"{title}\", which your task builds on, was finished after you started. Its work is on the branch {branch}: if yours does not have it yet, run `git merge --no-edit {branch}`, then change what no longer fits before you hand over.",
                branch = branch_of(&t.task)
            )
        } else {
            format!(
                "[captain] Task {id} \"{title}\", which your task builds on, was opened again: its result may change. See what is asked of it now (`capi task brief {id}`), and go on with what does not depend on that. You hear when it is done again."
            )
        };
        for run in runs {
            self.rt
                .run_control()
                .send_to_run(&run.id, &text, Origin::System)
                .await?;
        }
        Ok(())
    }
}

/// The agents at work on the tasks that wait for `t` and on the subtasks of those (a group in a
/// tree has no agent of its own), that began before it and did not do it.
fn builders(core: &Core, t: &Turn) -> Result<(String, Vec<Run>), CaptainError> {
    let got = core.task_get(&t.task)?;
    if got.blocks.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    let nodes = core.task_nodes()?;
    let mut below: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in nodes.values() {
        if let Some(p) = &n.task.parent_id {
            below.entry(p).or_default().push(&n.task.id);
        }
    }
    let mut todo: Vec<&str> = got.blocks.iter().map(String::as_str).collect();
    let (mut seen, mut out) = (HashSet::new(), Vec::new());
    while let Some(id) = todo.pop() {
        let at_work = nodes
            .get(id)
            .is_some_and(|n| n.task.intent == TaskIntent::Todo && n.task.archived_at.is_none());
        if !at_work || !seen.insert(id) {
            continue;
        }
        todo.extend(below.get(id).into_iter().flatten());
        let runs = core.run_list(&RunListParams {
            task_id: Some(id.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        })?;
        out.extend(runs.items.into_iter().filter(|r| {
            matches!(r.role, RunRole::Worker | RunRole::Leader)
                && r.trial_id.is_none()
                && r.state.is_live()
                && r.created_at < t.at
                && t.actor != format!("run:{}", r.id)
        }));
    }
    Ok((got.task.task.title, out))
}

#[cfg(test)]
#[path = "redone_tests.rs"]
mod tests;
