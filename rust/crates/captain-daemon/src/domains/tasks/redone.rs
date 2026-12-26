//! A task that waits for another starts once that one is done. When the first is then opened again
//! (the person wants CSV, not JSON), the second went on by the old result and landed it without a
//! word (exploratory TQ37, 12/23). Its agent is told when the first is opened again, and once more
//! when it is done, with the branch that has the new work. What a finished task was built on is for
//! the tree's leader: its news says so (scheduler/leaders/reopened.rs). `redone-heard.json` says
//! which of these were dealt with: the next daemon tells what this one did not get to.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::task::JoinSet;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Core, Run, RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use super::reworded::START_POLL;
use crate::domains::heard::{agents_are_back, since};
use crate::events::Committed;
use crate::run_control::short_id;

/// What became of a task that others may build on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Now {
    OpenAgain,
    Done,
    Cancelled,
}

impl Now {
    fn is(self, intent: TaskIntent) -> bool {
        match self {
            Self::OpenAgain => !matches!(intent, TaskIntent::Done | TaskIntent::Cancelled),
            Self::Done => intent == TaskIntent::Done,
            Self::Cancelled => intent == TaskIntent::Cancelled,
        }
    }
}

/// A task that others may build on, and what became of it.
#[derive(Debug)]
struct Turn {
    task: String,
    /// Who did it, and when.
    actor: String,
    at: String,
    now: Now,
    seq: u64,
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
                seq: e.seq,
            })
        })
        .collect()
}

impl Tasks {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn on_redone(self: &Arc<Self>, batch: &Committed) {
        for t in turns(batch) {
            self.redone.begin(t.seq);
            let me = Arc::clone(self);
            tokio::spawn(async move { me.tell_who_builds_on(t, false).await });
        }
    }

    /// Tells what the last daemon did not get to.
    pub(super) fn catch_up_redone(self: &Arc<Self>) -> Result<(), CaptainError> {
        let head = self.store.query(Core::last_seq)?;
        let missed = match self.redone.before {
            Some(mark) => turns(&since(&self.store, mark, "task")?),
            // The first start with this mark: nobody knows what became of older ones.
            None => Vec::new(),
        };
        for t in &missed {
            self.redone.begin(t.seq);
        }
        self.redone.saved(u64::try_from(head).unwrap_or(0));
        if missed.is_empty() {
            return Ok(());
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if agents_are_back(&me.rt, &me.store).await {
                for t in missed {
                    me.tell_who_builds_on(t, true).await;
                }
            }
        });
        Ok(())
    }

    /// `late`: the task may have changed once more since.
    async fn tell_who_builds_on(self: &Arc<Self>, t: Turn, late: bool) {
        let found = match self.store.query(|c| builders(c, &t)) {
            Ok(found) => found,
            Err(e) => {
                tracing::warn!(task = t.task, error = %e, "could not see who builds on a task");
                Vec::new()
            }
        };
        let t = Arc::new(t);
        // Each on its own: one that is still being started can take minutes.
        let mut all = JoinSet::new();
        for theirs in found {
            let (me, t) = (Arc::clone(self), Arc::clone(&t));
            all.spawn(async move {
                if let Err(e) = me.tell_builder(&t, &theirs, late).await {
                    tracing::warn!(task = t.task, error = %e, "could not tell who builds on a task");
                }
            });
        }
        while all.join_next().await.is_some() {}
        // While the daemon stops, an agent may not have got it: the next one tells it.
        if !self.rt.shutdown.is_cancelled() {
            self.redone.saved(t.seq);
        }
    }

    async fn tell_builder(
        &self,
        t: &Turn,
        theirs: &str,
        mut late: bool,
    ) -> Result<(), CaptainError> {
        let rc = self.rt.run_control();
        // An agent that is on its way read its brief before this, and cannot hear anything yet: it
        // waited for good for a word that had gone out (exploratory test, 12/26).
        while rc.is_preparing(theirs) {
            if self.rt.shutdown.is_cancelled() {
                return Ok(());
            }
            late = true;
            tokio::time::sleep(START_POLL).await;
        }
        let briefed = rc.briefed_again_at(theirs);
        let (task, runs) = self.store.query(|c| {
            let runs = at_work(c, theirs, t, briefed.as_deref())?;
            Ok((c.task_row(&t.task)?, runs))
        })?;
        // Changed again meanwhile: that has its own word.
        if runs.is_empty() || (late && !t.now.is(task.intent)) {
            return Ok(());
        }
        let (tree, theirs) = self
            .store
            .query(|c| Ok((root_of(c, &t.task)?, root_of(c, theirs)?)))?;
        let (id, title) = (short_id(&t.task), task.title);
        for run in runs {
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
            rc.send_to_run(&run.id, &text, Origin::System).await?;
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

fn root_of(core: &Core, id: &str) -> Result<Task, CaptainError> {
    let mut t = core.task_row(id)?;
    while let Some(parent) = &t.parent_id {
        t = core.task_row(parent)?;
    }
    Ok(t)
}

/// The tasks at work that wait for `t`, and the subtasks of those: a group in a tree has no agent of
/// its own.
fn builders(core: &Core, t: &Turn) -> Result<Vec<String>, CaptainError> {
    let mut todo = core.task_get(&t.task)?.blocks;
    if todo.is_empty() {
        return Ok(todo);
    }
    let nodes = core.task_nodes()?;
    let mut below: HashMap<&str, Vec<&String>> = HashMap::new();
    for n in nodes.values() {
        if let Some(p) = &n.task.parent_id {
            below.entry(p).or_default().push(&n.task.id);
        }
    }
    let mut found = Vec::new();
    while let Some(id) = todo.pop() {
        let open = nodes
            .get(&id)
            .is_some_and(|n| n.task.intent == TaskIntent::Todo && n.task.archived_at.is_none());
        if !open || found.contains(&id) {
            continue;
        }
        todo.extend(
            below
                .get(id.as_str())
                .into_iter()
                .flatten()
                .copied()
                .cloned(),
        );
        found.push(id);
    }
    Ok(found)
}

/// The agents at work on `task` that read what it is to do before `t` and did not do that. The
/// newest of them read it at `briefed`, before its run was recorded.
fn at_work(
    core: &Core,
    task: &str,
    t: &Turn,
    briefed: Option<&str>,
) -> Result<Vec<Run>, CaptainError> {
    let now = core.task_row(task)?;
    if now.intent != TaskIntent::Todo || now.archived_at.is_some() {
        return Ok(Vec::new());
    }
    let runs = core
        .run_list(&RunListParams {
            task_id: Some(task.to_owned()),
            limit: Some(50),
            ..RunListParams::default()
        })?
        .items;
    // One that a restart carried on read its task when the first of its runs began.
    let read_before = |r: &Run| {
        let mut part = Some(r);
        while let Some(r) = part {
            if t.actor == format!("run:{}", r.id) {
                return false;
            }
            let read = briefed.filter(|b| r.created_at.as_str() >= *b);
            if read.unwrap_or(&r.created_at) < t.at.as_str() {
                return true;
            }
            let before = r.resumed_from.as_deref().filter(|_| read.is_none());
            part = runs.iter().find(|o| Some(o.id.as_str()) == before);
        }
        false
    };
    Ok(runs
        .iter()
        .filter(|r| {
            matches!(r.role, RunRole::Worker | RunRole::Leader)
                && r.trial_id.is_none()
                && r.state.is_live()
                && read_before(r)
        })
        .cloned()
        .collect())
}

#[cfg(test)]
#[path = "redone_tests.rs"]
mod tests;
