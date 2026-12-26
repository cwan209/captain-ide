//! A task that waits for another starts once that one is done. When the first is then opened again
//! (the person wants CSV, not JSON), the second went on by the old result and landed it without a
//! word (exploratory TQ37, 12/23). Its agent is told when the first is opened again, and once more
//! when it is done, with the branch that has the new work. What a finished task was built on is for
//! the tree's leader: its news says so (scheduler/leaders/reopened.rs).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Core, Run, RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use crate::events::Committed;
use crate::run_control::short_id;

/// What became of a task that others may build on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    OpenAgain,
    Done,
    Cancelled,
}

/// A task that others may build on, and what became of it.
#[derive(Debug)]
struct Turn {
    task: String,
    /// Who did it, and when.
    actor: String,
    at: String,
    now: Now,
}

fn turns(batch: &Committed) -> Vec<Turn> {
    let text = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_owned();
    batch
        .0
        .iter()
        .filter(|e| e.entity == "task" && text(e.json.get("type")) == "task.updated")
        .filter_map(|e| {
            let intent = |side: &str| text(e.json.pointer(&format!("/payload/{side}/intent")));
            let now = match (intent("before").as_str(), intent("after").as_str()) {
                ("done", "todo") => Now::OpenAgain,
                (before, "done") if before != "done" => Now::Done,
                (before, "cancelled") if before != "cancelled" => Now::Cancelled,
                _ => return None,
            };
            Some(Turn {
                task: e.entity_id.clone(),
                actor: text(e.json.get("actor")),
                at: text(e.json.get("ts")),
                now,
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
        let Builders { title, tree, runs } = self.store.query(|c| builders(c, t))?;
        if runs.is_empty() {
            return Ok(());
        }
        let id = short_id(&t.task);
        for (run, theirs) in runs {
            let text = match t.now {
                Now::Done => format!(
                    "[capi] Task {id} \"{title}\", which your task builds on, was finished after you started. {}, then change what no longer fits before you hand over.",
                    self.place_of(&tree, &theirs)
                        .await
                        .where_it_is(&t.task, &self.worktrees.branch_of(&t.task))
                ),
                Now::Cancelled => format!(
                    "[capi] Task {id} \"{title}\", which your task builds on, was cancelled: nothing more comes of it. What you have of it stays on your branch. Go on without the rest, and say what is missing when you hand over."
                ),
                Now::OpenAgain => format!(
                    "[capi] Task {id} \"{title}\", which your task builds on, was opened again: its result may change. See what is asked of it now (`capi task brief {id}`), and go on with what does not depend on that. You hear when it is done again."
                ),
            };
            self.rt
                .run_control()
                .send_to_run(&run.id, &text, Origin::System)
                .await?;
        }
        Ok(())
    }

    /// Where an agent of the tree `builder` finds the work of the tree `done`, both given by their
    /// main task, which holds the repository.
    async fn place_of(&self, done: &Task, builder: &Task) -> Place {
        match (done.no_repo, builder.no_repo) {
            (true, true) if done.id == builder.id => return Place::Folder,
            (false, false) if done.id == builder.id => return Place::Branch,
            (false, false) => {}
            _ => return Place::Elsewhere,
        }
        // One repository goes by its name, its path, or by nothing for the workspace's own.
        let repo = |t: &Task| {
            let id = t.id.clone();
            async move { self.worktrees.repo_for(Some(&id)).await.ok() }
        };
        match (repo(done).await, repo(builder).await) {
            (Some(theirs), Some(ours)) if theirs == ours => Place::Branch,
            _ => Place::Elsewhere,
        }
    }
}

/// Where an agent finds the work its task builds on. One in a plain folder was told to merge a
/// branch that is not there (exploratory test 12/23).
#[derive(Debug, Clone, Copy)]
enum Place {
    /// In a branch of the agent's own repository.
    Branch,
    /// In the plain folder the whole tree works in.
    Folder,
    /// Another repository, or another tree's folder.
    Elsewhere,
}

impl Place {
    fn where_it_is(self, task: &str, branch: &str) -> String {
        match self {
            Self::Branch => format!(
                "Its work is on the branch {branch}: if yours does not have it yet, run `git merge --no-edit {branch}`"
            ),
            Self::Folder => "Its files are in the folder you work in: read them again".to_owned(),
            Self::Elsewhere => format!(
                "Its work is not in the place you work in: see what it made (`capi artifact list --task-id {}`)",
                short_id(task)
            ),
        }
    }
}

/// Who is to hear of a task, `title`. Trees are given by their main task: it holds the repository.
#[derive(Debug)]
struct Builders {
    title: String,
    tree: Task,
    runs: Vec<(Run, Task)>,
}

fn root_of(core: &Core, id: &str) -> Result<Task, CaptainError> {
    let mut t = core.task_row(id)?;
    while let Some(parent) = &t.parent_id {
        t = core.task_row(parent)?;
    }
    Ok(t)
}

/// The agents at work on the tasks that wait for `t` and on the subtasks of those (a group in a
/// tree has no agent of its own), that began before it and did not do it.
fn builders(core: &Core, t: &Turn) -> Result<Builders, CaptainError> {
    let got = core.task_get(&t.task)?;
    let mut found = Builders {
        title: got.task.task.title,
        tree: root_of(core, &t.task)?,
        runs: Vec::new(),
    };
    if got.blocks.is_empty() {
        return Ok(found);
    }
    let nodes = core.task_nodes()?;
    let mut below: HashMap<&str, Vec<&str>> = HashMap::new();
    for n in nodes.values() {
        if let Some(p) = &n.task.parent_id {
            below.entry(p).or_default().push(&n.task.id);
        }
    }
    let mut todo: Vec<&str> = got.blocks.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    while let Some(id) = todo.pop() {
        let at_work = nodes
            .get(id)
            .is_some_and(|n| n.task.intent == TaskIntent::Todo && n.task.archived_at.is_none());
        if !at_work || !seen.insert(id) {
            continue;
        }
        todo.extend(below.get(id).into_iter().flatten());
        let tree = root_of(core, id)?;
        let runs = core.run_list(&RunListParams {
            task_id: Some(id.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        })?;
        let at_work = runs.items.into_iter().filter(|r| {
            matches!(r.role, RunRole::Worker | RunRole::Leader)
                && r.trial_id.is_none()
                && r.state.is_live()
                && r.created_at < t.at
                && t.actor != format!("run:{}", r.id)
        });
        found.runs.extend(at_work.map(|r| (r, tree.clone())));
    }
    Ok(found)
}

#[cfg(test)]
#[path = "redone_tests.rs"]
mod tests;
