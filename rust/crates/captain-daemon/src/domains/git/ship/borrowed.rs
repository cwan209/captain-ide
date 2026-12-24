//! A subtask that moves to another tree takes along what its branch was cut from: the finished
//! subtasks of the tree it leaves (`moved.rs`). Its new tree then landed their work on the default
//! branch too, while their own tree was still at work, and nobody was told (exploratory TQ32,
//! 12/23). The person is asked first; the moved subtask may need that work, so Captain does not
//! take it out itself.

use std::collections::HashSet;
use std::path::Path;

use captain_core::{Core, ReadEventsParams, Task, TaskIntent, WorktreeRecord};
use captain_protocol::CaptainError;
use serde_json::{Map, Value};

use super::ShipTrees;
use crate::domains::git::cmd::git_ok;
use crate::domains::git::land::{by_hand, kept, no_host};
use crate::domains::plans::top_of;

/// Work named on the card.
const SHOWN: usize = 5;

const NEVER: &str = "That tree was cancelled, so waiting for it changes nothing.";

impl ShipTrees {
    /// What to ask the person when `branch` holds work of a tree that is not finished.
    pub(super) async fn borrowed(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<String>, CaptainError> {
        if !self.worktrees.branch_exists(repo, base).await {
            return Ok(None);
        }
        let base_ref = format!("refs/heads/{base}");
        let theirs = self.of_trees(task, repo, branch, &base_ref, false).await?;
        if theirs.is_empty() {
            return Ok(None);
        }
        // The rest of a tree is often cancelled once the one good part is moved out of it: the
        // person was told to wait for it all the same (exploratory test 12/23).
        let to_come = |t: &&Task| t.intent != TaskIntent::Cancelled && t.archived_at.is_none();
        let wait = theirs
            .iter()
            .map(|(_, tree)| tree)
            .find(to_come)
            .map_or_else(
                || NEVER.to_owned(),
                |tree| {
                    format!(
                        "To wait, choose Try again once \"{}\" is finished.",
                        tree.title
                    )
                },
            );
        Ok(Some(format!(
            "{} its branch also holds work of a tree that is not finished; what was moved from there was built on it, and merging would bring it into {base} too: {}. {} {wait} To merge it all now: {}",
            no_host(base),
            named(&theirs),
            kept(branch, base),
            by_hand(repo, branch)
        )))
    }

    /// What the text of the tree's PR says about it: the reviewer sees the files and no reason.
    pub(super) async fn borrowed_in_pr(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<String, CaptainError> {
        let base_ref = self.worktrees.branch_ref(repo, base).await;
        let mut before = self.of_trees(task, repo, branch, &base_ref, true).await?;
        let mut theirs = self.of_trees(task, repo, branch, &base_ref, false).await?;
        let moved = if task.parent_id.is_some() {
            // A subtask with a PR of its own, moved here from a tree still at work: what it was
            // built on there may have its own PR too (exploratory TQ83, 12/24).
            let mut without_pr = Vec::new();
            for work in theirs {
                if self.open_pr_of(repo, &work.0).await?.is_some() {
                    before.push(work);
                } else {
                    without_pr.push(work);
                }
            }
            theirs = without_pr;
            "It"
        } else {
            "A part of this task"
        };
        let first = self.first_to_merge(repo, before).await?;
        if theirs.is_empty() {
            return Ok(first);
        }
        Ok(format!(
            "{first}> This PR also holds work of a task that was not finished when it was opened: {}. {moved} was moved from there and built on it.\n\n",
            named(&theirs)
        ))
    }

    /// A task may build on a finished tree whose PR waits for its review. Its own PR then shows that
    /// work too, and nothing said so (real Claude, 12/23).
    async fn first_to_merge(
        &self,
        repo: &Path,
        before: Vec<(Task, Task)>,
    ) -> Result<String, CaptainError> {
        let mut prs = Vec::new();
        for (t, _) in before {
            // Without one it was merged as a squash, or is part of what another of these brings.
            if let Some(url) = self.open_pr_of(repo, &t).await? {
                prs.push(format!("{url} (\"{}\")", t.title));
            }
        }
        if prs.is_empty() {
            return Ok(String::new());
        }
        Ok(format!(
            "> This PR builds on work that is not merged yet, and shows it too. Merge first: {}.\n\n",
            prs.join(", ")
        ))
    }

    async fn open_pr_of(&self, repo: &Path, task: &Task) -> Result<Option<String>, CaptainError> {
        self.pr_of(repo, &self.worktrees.branch_of(&task.id), "open")
            .await
    }

    /// The work in `branch` and not in `base_ref` that belongs to trees other than that of `task`,
    /// each with its tree: to the unfinished ones, or to the finished. With the finished ones also
    /// parts of its own tree that have their own PRs, when `task` is such a part: its base says
    /// nothing of those it does not wait for.
    async fn of_trees(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base_ref: &str,
        finished: bool,
    ) -> Result<Vec<(Task, Task)>, CaptainError> {
        let opts = self.worktrees.git_options(repo);
        let (tip, without) = (format!("refs/heads/{branch}"), format!("^{base_ref}"));
        let new = Box::pin(git_ok(repo, &["rev-list", &tip, &without], &opts)).await?;
        let new: HashSet<&str> = new.lines().collect();
        let heads = [
            "for-each-ref",
            "--format=%(objectname) %(refname:short)",
            "refs/heads/",
        ];
        let heads = Box::pin(git_ok(repo, &heads, &opts)).await?;
        let heads: Vec<(&str, &str)> = heads.lines().filter_map(|l| l.split_once(' ')).collect();
        let inside: HashSet<(&str, &str)> = heads
            .iter()
            .copied()
            .filter(|(sha, _)| new.contains(sha))
            .collect();
        let part = finished && task.parent_id.is_some() && self.worktrees.is_pr_unit(task)?;
        let found = self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let mine = nodes.get(&task.id).and_then(|n| top_of(&nodes, n));
            let mut theirs = Vec::new();
            for w in c.worktrees_all()? {
                // Cut there with nothing of its own yet: a branch at its start is no work.
                let own = |(sha, name): &(&str, &str)| *name == w.branch && *sha != w.base_sha;
                let whole = inside.iter().any(own);
                let here = whole || !finished && heads.iter().any(|(_, name)| *name == w.branch);
                let Some(n) = nodes.get(&w.task_id).filter(|_| here) else {
                    continue;
                };
                let Some(top) = top_of(&nodes, n).and_then(|id| nodes.get(&id)) else {
                    continue;
                };
                let beside = n.task.parent_id == task.parent_id && n.task.id != task.id;
                if part && whole && beside {
                    theirs.push((whole, w, (n.task.clone(), top.task.clone())));
                    continue;
                }
                // A finished tree's work was checked as a whole, and is on its way out itself.
                let done = top.task.intent == TaskIntent::Done;
                if Some(&top.task.id) == mine.as_ref() || done != finished {
                    continue;
                }
                // Merged here while it was part of this tree, and moved away later.
                let left_here = parents_before(c, &w.task_id)?
                    .iter()
                    .filter_map(|p| nodes.get(p))
                    .any(|p| top_of(&nodes, p).as_ref() == Some(&task.id));
                if !left_here {
                    theirs.push((whole, w, (n.task.clone(), top.task.clone())));
                }
            }
            Ok(theirs)
        })?;
        let mut theirs = Vec::new();
        for (whole, w, work) in found {
            if whole || self.begun_in(repo, &w, &new).await {
                theirs.push(work);
            }
        }
        Ok(theirs)
    }

    /// Whether work of `w` is among the commits `new`, though its branch went on since: the card
    /// said that the default branch had been rewritten (exploratory P63b, 12/23). Only what was
    /// made on that branch, not what was merged into it: that may be this tree's own.
    async fn begun_in(&self, repo: &Path, w: &WorktreeRecord, new: &HashSet<&str>) -> bool {
        let (tip, without) = (
            format!("refs/heads/{}", w.branch),
            format!("^{}", w.base_sha),
        );
        let args = ["rev-list", "--first-parent", &tip, &without];
        let opts = self.worktrees.git_options(repo);
        Box::pin(git_ok(repo, &args, &opts))
            .await
            .is_ok_and(|own| own.lines().any(|sha| new.contains(sha)))
    }
}

/// The work by name; a tree's own branch only collects its subtasks' work, so they say more.
fn named(theirs: &[(Task, Task)]) -> String {
    let (kids, trees): (Vec<_>, Vec<_>) = theirs.iter().partition(|(t, top)| t.id != top.id);
    let theirs = if kids.is_empty() { trees } else { kids };
    let mut names: Vec<String> = theirs
        .iter()
        .take(SHOWN)
        .map(|(t, top)| format!("\"{}\" › \"{}\"", top.title, t.title))
        .collect();
    if theirs.len() > SHOWN {
        names.push(format!("{} more", theirs.len() - SHOWN));
    }
    names.join(", ")
}

/// The tasks that `id` was a subtask of before it was moved.
pub(super) fn parents_before(c: &Core, id: &str) -> Result<Vec<String>, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        limit: Some(i64::MAX),
        entity: Some("task".into()),
        entity_id: Some(id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let parent =
        |p: &Map<String, Value>| Some(p.get("before")?.get("parentId")?.as_str()?.to_owned());
    Ok(events
        .iter()
        .filter(|e| e.kind == "task.moved")
        .filter_map(|e| parent(&e.payload))
        .collect())
}

#[cfg(test)]
#[path = "borrowed_tests.rs"]
mod tests;
