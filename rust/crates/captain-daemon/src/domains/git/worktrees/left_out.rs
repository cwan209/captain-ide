//! Finished work a tree's branch does not have. Twice a tree was verified and landed without some of
//! its subtasks' commits while everything showed done (exploratory X1 and D14, 12/22), for reasons
//! nobody had thought of; so it is looked up, whatever the reason.

use std::collections::HashSet;
use std::path::Path;

use captain_core::{Task, TaskIntent, WorktreeRecord};
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::domains::git::land::{git_in, has_no_origin};
use crate::domains::git::ship::again::delivered;
use crate::run_control::short_id;

/// A finished task under another whose branch lacks its commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub task_id: String,
    pub title: String,
    pub branch: String,
    /// The branch is not there any more, and its work was never merged.
    pub gone: Option<Gone>,
}

/// The last commit Captain saw on a branch that is not there any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    pub sha: String,
    /// The command that makes the branch again; `None` once git has thrown the commit away.
    pub bring_back: Option<String>,
    /// `git -C <the repository>`.
    pub git: String,
}

/// What is missing from `task`'s branch, and how to go on.
#[must_use]
pub fn describe(task: &Task, branch: &str, left: &[LeftOut]) -> String {
    let (gone, left): (Vec<&LeftOut>, Vec<&LeftOut>) = left.iter().partition(|l| l.gone.is_some());
    let mut said: Vec<String> = gone.iter().filter_map(|l| deleted(task, l)).collect();
    if !left.is_empty() {
        said.push(not_merged(task, branch, &left));
    }
    said.join("\n\n")
}

fn deleted(task: &Task, l: &LeftOut) -> Option<String> {
    let gone = l.gone.as_ref()?;
    let (id, sub) = (short_id(&task.id), short_id(&l.task_id));
    let start = format!(
        "\"{}\" would go out without finished work: \"{}\" shows done, but its branch {} is gone and its work was never merged.",
        task.title, l.title, l.branch
    );
    let drop = "If the work is not wanted, set it to cancelled.";
    Some(match &gone.bring_back {
        Some(cmd) => format!(
            "{start} Its last commit is still in the repository. To bring it back, run `{cmd}`, then `capi task verify {id}`. {drop}"
        ),
        None => format!(
            "{start} The repository does not have its last commit {} either. If an older copy of the repository does, fetch it from there: `{} fetch <the other copy> {branch}:{branch}`, then `capi task verify {id}`. Otherwise reopen it to have it done again: `capi task set {sub} --intent todo --expect-version <v>`. {drop}",
            gone.sha,
            gone.git,
            branch = l.branch,
        ),
    })
}

fn not_merged(task: &Task, branch: &str, left: &[&LeftOut]) -> String {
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
        "\"{title}\" would go out without finished work: {names} shows done, but its commits are not in {branch}. Nothing is lost, they are on the branch named. Either reopen it (`capi task set {first} --intent todo --expect-version <v>`) and have its worker merge {branch} into its branch, or merge it by hand in this task's worktree and run `capi task verify {id}`. If the work is not wanted, set it to cancelled.",
        title = task.title,
        names = names.join(", "),
    )
}

impl Worktrees {
    /// Finished tasks under `task_id`, at any depth, whose commits are not on its branch. One
    /// under another of them is not listed: it comes with that one.
    pub async fn left_out(&self, task_id: &str) -> Result<Vec<LeftOut>, CaptainError> {
        let task = self.task(task_id)?;
        let Some(own) = self.record_of(&task.id)? else {
            return Ok(Vec::new());
        };
        let repo = Path::new(&own.repo);
        // Each subtask ships its own branch then.
        let units = task.pr_per_subtask == Some(true) && !has_no_origin(self, repo).await?;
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
            let there = self.branch_exists(repo, &w.branch).await;
            let gone = if there {
                None
            } else {
                self.gone(repo, &w, &into).await?
            };
            if gone.is_some() || (there && !self.is_ancestor(repo, &from, &into).await) {
                let t = self.task(&w.task_id)?;
                let left = LeftOut {
                    task_id: w.task_id,
                    title: t.title,
                    branch: w.branch,
                    gone,
                };
                out.push((t.parent_id, left));
            }
        }
        let all: HashSet<String> = out.iter().map(|(_, l)| l.task_id.clone()).collect();
        out.retain(|(parent, _)| parent.as_ref().is_none_or(|p| !all.contains(p)));
        // After its PR was merged people delete the branches: a squash has the work, but none of
        // these commits.
        if out.iter().any(|(_, l)| l.gone.is_some()) && delivered(self, repo, &own.branch).await? {
            out.retain(|(_, l)| l.gone.is_none());
        }
        Ok(out.into_iter().map(|(_, l)| l).collect())
    }

    /// Merges what [`Self::left_out`] finds: every finished task under `task_id` into the one above
    /// it, the deepest first. What does not merge is told as after any other merge.
    pub async fn bring_in(&self, task_id: &str) -> Result<(), CaptainError> {
        if self.left_out(task_id).await?.is_empty() {
            return Ok(());
        }
        let top = self.task(task_id)?.id;
        let mut into: Vec<(usize, String)> = Vec::new();
        for w in self.store().query(|c| c.worktrees_in_subtree(&top))? {
            if w.task_id == top || !self.finished_up_to(&w.task_id, &top)? {
                continue;
            }
            let mut above = Vec::new();
            let mut at = self.task(&w.task_id)?;
            while at.id != top
                && let Some(p) = at.parent_id
            {
                at = self.task(&p)?;
                above.push(p);
            }
            let depth = above.len();
            into.extend(above.into_iter().enumerate().map(|(i, p)| (depth - i, p)));
        }
        into.sort_by(|a, b| b.cmp(a));
        into.dedup();
        for (_, parent) in into {
            self.integrate(&parent).await?;
        }
        Ok(())
    }

    /// `w`'s branch is not there: what it had last, unless that is in `into`.
    async fn gone(
        &self,
        repo: &Path,
        w: &WorktreeRecord,
        into: &str,
    ) -> Result<Option<Gone>, CaptainError> {
        let mut seen: Vec<String> = Vec::new();
        for c in self.store().query(|c| c.task_commits(&w.task_id))? {
            seen.push(c.sha);
        }
        let Some(last) = seen.last().cloned() else {
            return Ok(None);
        };
        seen.extend(w.merged_sha.clone());
        for sha in &seen {
            if self.is_ancestor(repo, sha, into).await {
                return Ok(None);
            }
        }
        let there = format!("{last}^{{commit}}");
        let there = self.raw(repo, &["cat-file", "-e", &there]).await.code == 0;
        Ok(Some(Gone {
            bring_back: there.then(|| format!("{} branch {} {last}", git_in(repo), w.branch)),
            git: git_in(repo),
            sha: last,
        }))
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
    use super::describe;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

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

    /// Exploratory MR42 (12/23): the branches were cleaned up between two subtasks; the first
    /// one's work was delivered nowhere, and everything showed done.
    #[tokio::test]
    async fn work_whose_branch_was_deleted_is_found_and_can_come_back() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"}));
        let part = create(&f.store, json!({"title": "part", "parentId": root.id}));
        let repo = f.tmp.path().join("ws");
        f.wt.ensure(&root.id).await.unwrap();
        let w = f.wt.ensure(&part.id).await.unwrap();
        let dir = std::path::Path::new(&w.path);
        commit_file(dir, "p.txt", "p");
        let sha = sh_git(dir, &["rev-parse", "HEAD"]);
        f.wt.scan_commits(&part.id, None).await.unwrap();
        set_intent(&f.store, &part.id, TaskIntent::Done);
        let clean = || {
            sh_git(&repo, &["worktree", "remove", "--force", &w.path]);
            sh_git(&repo, &["branch", "-D", &w.branch]);
        };
        clean();
        let left = f.wt.left_out(&root.id).await.unwrap();
        let said = describe(&root, &f.wt.branch_of(&root.id), &left);
        let back = format!("branch {} {sha}`", w.branch);
        assert!(said.contains(&back), "{said}");
        sh_git(&repo, &["branch", &w.branch, &sha]);
        f.wt.integrate(&root.id).await.unwrap();
        assert!(f.wt.left_out(&root.id).await.unwrap().is_empty());
        // Merged by now: the branch is nobody's loss.
        sh_git(&repo, &["worktree", "prune"]);
        if std::path::Path::new(&w.path).exists() {
            sh_git(&repo, &["worktree", "remove", "--force", &w.path]);
        }
        sh_git(&repo, &["branch", "-D", &w.branch]);
        assert!(f.wt.left_out(&root.id).await.unwrap().is_empty());
    }
}
