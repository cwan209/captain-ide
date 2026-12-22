//! Finished work a tree's branch does not have. Twice a tree was verified and landed without some of
//! its subtasks' commits while everything showed done (exploratory X1 and D14, 12/22), for reasons
//! nobody had thought of; so it is looked up, whatever the reason.

use std::collections::HashSet;
use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::{IntegrationMode, Worktrees};
use crate::domains::git::land::has_no_origin;
use crate::run_control::short_id;

/// A finished task under another whose branch lacks its commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub task_id: String,
    pub title: String,
    pub branch: String,
}

/// What is missing from `task`'s branch, and how to go on.
#[must_use]
pub fn describe(task: &Task, left: &[LeftOut]) -> String {
    let names: Vec<String> = left
        .iter()
        .map(|l| format!("\"{}\" (branch {})", l.title, l.branch))
        .collect();
    let first = left
        .first()
        .map(|l| short_id(&l.task_id))
        .unwrap_or_default();
    let id = short_id(&task.id);
    format!(
        "\"{title}\" would go out without finished work: {names} shows done, but its commits are not in captain/{full}. Nothing is lost, they are on the branch named. Either reopen it (`capi task set {first} --intent todo --expect-version <v>`) and have its worker merge captain/{full} into its branch, or merge it by hand in this task's worktree and run `capi task verify {id}`. If the work is not wanted, set it to cancelled.",
        title = task.title,
        names = names.join(", "),
        full = task.id,
    )
}

impl Worktrees {
    /// Finished tasks under `task_id`, at any depth, whose commits are not on its branch. One
    /// under another of them is not listed: it comes with that one.
    pub async fn left_out(&self, task_id: &str) -> Result<Vec<LeftOut>, CaptainError> {
        if self.mode() == IntegrationMode::Direct {
            return Ok(Vec::new());
        }
        let task = self.task(task_id)?;
        let Some(own) = self.record_of(&task.id)? else {
            return Ok(Vec::new());
        };
        let repo = Path::new(&own.repo);
        // Each subtask ships its own branch then.
        let units = task.pr_per_subtask == Some(true) && !has_no_origin(self, repo).await;
        if units || !self.branch_exists(repo, &own.branch).await {
            return Ok(Vec::new());
        }
        let into = format!("refs/heads/{}", own.branch);
        let mut out: Vec<(Option<String>, LeftOut)> = Vec::new();
        for w in self.store().query(|c| c.worktrees_in_subtree(&task.id))? {
            if w.task_id == task.id || !self.finished_up_to(&w.task_id, &task.id)? {
                continue;
            }
            let from = format!("refs/heads/{}", w.branch);
            if self.branch_exists(repo, &w.branch).await
                && !self.is_ancestor(repo, &from, &into).await
            {
                let t = self.task(&w.task_id)?;
                let left = LeftOut {
                    task_id: w.task_id,
                    title: t.title,
                    branch: w.branch,
                };
                out.push((t.parent_id, left));
            }
        }
        let all: HashSet<String> = out.iter().map(|(_, l)| l.task_id.clone()).collect();
        out.retain(|(parent, _)| parent.as_ref().is_none_or(|p| !all.contains(p)));
        Ok(out.into_iter().map(|(_, l)| l).collect())
    }

    /// `id` and every task between it and `top` are done: what is under a cancelled task went with
    /// it, and what is under an open one is not due yet.
    fn finished_up_to(&self, id: &str, top: &str) -> Result<bool, CaptainError> {
        let mut at = self.task(id)?;
        loop {
            if at.intent != TaskIntent::Done {
                return Ok(false);
            }
            match at.parent_id {
                Some(p) if p != top => at = self.task(&p)?,
                _ => return Ok(true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use captain_core::TaskIntent;
    use serde_json::json;

    use super::super::tests::fx;
    use crate::testkit::{commit_file, create, set_intent};

    #[tokio::test]
    async fn finished_work_missing_from_the_branch_is_found_at_any_depth() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let group = create(&f.store, json!({"title": "group", "parentId": root.id}));
        let part = create(&f.store, json!({"title": "part", "parentId": group.id}));
        for t in [&root, &group] {
            f.wt.ensure(&t.id).await.unwrap();
        }
        let w = f.wt.ensure(&part.id).await.unwrap();
        commit_file(std::path::Path::new(&w.path), "p.txt", "p");
        let left = async || -> Vec<String> {
            let l = f.wt.left_out(&root.id).await.unwrap();
            l.into_iter().map(|l| l.task_id).collect()
        };
        set_intent(&f.store, &part.id, TaskIntent::Done);
        assert!(left().await.is_empty(), "its group is not done yet");
        set_intent(&f.store, &group.id, TaskIntent::Done);
        assert_eq!(left().await, std::slice::from_ref(&part.id));
        // Merged into the group only: the root still lacks both.
        f.wt.integrate(&group.id).await.unwrap();
        assert_eq!(left().await, std::slice::from_ref(&group.id));
        f.wt.integrate(&root.id).await.unwrap();
        assert!(left().await.is_empty());
        commit_file(std::path::Path::new(&w.path), "p2.txt", "p");
        assert_eq!(left().await, std::slice::from_ref(&part.id));
        set_intent(&f.store, &group.id, TaskIntent::Cancelled);
        assert!(left().await.is_empty(), "dropped with its group");
    }
}
