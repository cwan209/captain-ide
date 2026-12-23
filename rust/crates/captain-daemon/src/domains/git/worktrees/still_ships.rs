//! A finished subtask is merged into its parent's branch at once (§19.3), so cancelling or deleting
//! it later does not take its changes out: they shipped with the tree and nobody was told
//! (exploratory V7, 12/22). Captain does not take them out by itself, as other subtasks may build
//! on them; it says so, with the command that does.

use std::path::Path;

use captain_protocol::CaptainError;
use serde::Serialize;

use super::{Worktrees, branch_of};
use crate::domains::git::land::git_in;

/// Where the changes of a subtask that is going away already are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StillShips {
    /// The task they ship with: the subtask's parent.
    pub task_id: String,
    pub title: String,
    pub branch: String,
    /// The command that takes them out of that branch.
    pub undo: String,
}

impl Worktrees {
    /// `None` when nothing of `task_id` is in its parent's branch, or all of it is on the default
    /// branch already. Also when git cannot tell (the repository was moved, the parent's branch is
    /// gone): it is a remark, and must not keep the task from being cancelled or deleted.
    pub async fn still_ships(&self, task_id: &str) -> Result<Option<StillShips>, CaptainError> {
        let task = self.task(task_id)?;
        let Some(parent) = &task.parent_id else {
            return Ok(None);
        };
        // Its own PR delivers it, not the parent's branch.
        if self.is_pr_unit(&task)? {
            return Ok(None);
        }
        let into = self
            .record_of(parent)?
            .filter(|r| r.removed_at.is_none() && Path::new(&r.path).is_dir());
        let Some(into) = into else {
            return Ok(None);
        };
        let repo = Path::new(&into.repo);
        // Every merge of it: one that was reopened and finished again has several. By subject
        // (`merge_one`), which survives a parent branch that other work was merged into.
        let subject = format!("Merge {}", branch_of(&task.id));
        let grep = format!("--grep={subject}");
        let tip = format!("refs/heads/{}", into.branch);
        let not_landed = format!("^{}", self.default_ref(repo).await);
        let args = [
            "log",
            "--first-parent",
            "--merges",
            "--fixed-strings",
            &grep,
            "--format=%H %s",
            &tip,
            &not_landed,
        ];
        let taken_out = [
            "log",
            "--format=%b",
            "--grep=^This reverts commit",
            &tip,
            &not_landed,
        ];
        let (log, taken_out) = match (self.g(repo, &args).await, self.g(repo, &taken_out).await) {
            (Ok(l), Ok(t)) => (l, t),
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(task = task_id, error = %e, "cannot tell whether its changes ship anyway");
                return Ok(None);
            }
        };
        let merges: Vec<&str> = log
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(sha, s)| *s == subject && !taken_out.contains(sha))
            .map(|(sha, _)| sha.get(..12).unwrap_or(sha))
            .collect();
        if merges.is_empty() {
            return Ok(None);
        }
        Ok(Some(StillShips {
            title: self.task(parent)?.title,
            task_id: parent.clone(),
            undo: format!(
                "{} revert --no-edit -m 1 {}",
                git_in(Path::new(&into.path)),
                merges.join(" ")
            ),
            branch: into.branch,
        }))
    }

    /// For the parent's history: its leader, and whoever wonders later, never saw the reply.
    pub fn note_still_ships(&self, title: &str, how: &str, s: &StillShips) {
        let text = format!(
            "\"{title}\" was {how}, but its changes are already in {} and ship with it. To take them out: {}",
            s.branch, s.undo
        );
        if let Err(e) = self.log_note(&s.task_id, text) {
            tracing::warn!(task = s.task_id, error = %e, "changes that ship anyway are not noted");
        }
    }
}

#[cfg(test)]
mod tests {
    use captain_core::TaskIntent;
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::tests::fx;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    #[tokio::test]
    async fn merged_work_is_named_until_it_is_taken_out() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"})).id;
        let parent = f.wt.ensure(&root).await.unwrap().path;
        let mut kids = Vec::new();
        for file in ["a.txt", "b.txt"] {
            let t = create(&f.store, json!({"title": file, "parentId": root})).id;
            let w = f.wt.ensure(&t).await.unwrap();
            commit_file(Path::new(&w.path), file, "x\n");
            kids.push((t, w.path));
        }
        let (a, dir) = &kids[0];
        assert_eq!(f.wt.still_ships(a).await.unwrap(), None, "not merged yet");
        set_intent(&f.store, a, TaskIntent::Done);
        f.wt.integrate(&root).await.unwrap();
        // Reopened and finished again: two merges to take out.
        commit_file(Path::new(dir), "a.txt", "y\n");
        f.wt.integrate(&root).await.unwrap();

        let s = f.wt.still_ships(a).await.unwrap().unwrap();
        assert_eq!((&s.task_id, s.title.as_str()), (&root, "root"));
        assert_eq!(s.branch, branch_of(&root));
        assert_eq!(f.wt.still_ships(&kids[1].0).await.unwrap(), None);
        assert_eq!(f.wt.still_ships(&root).await.unwrap(), None);

        let undo: Vec<&str> = s.undo.split(' ').skip(3).collect();
        assert_eq!(undo.len(), 6, "{}", s.undo);
        sh_git(Path::new(&parent), &undo);
        assert!(!Path::new(&parent).join("a.txt").exists());
        assert_eq!(f.wt.still_ships(a).await.unwrap(), None, "taken out");
    }

    #[tokio::test]
    async fn work_already_on_the_default_branch_is_not_news() {
        let f = fx();
        let root = create(&f.store, json!({"title": "root"})).id;
        f.wt.ensure(&root).await.unwrap();
        let a = create(&f.store, json!({"title": "a", "parentId": root})).id;
        let w = f.wt.ensure(&a).await.unwrap();
        commit_file(Path::new(&w.path), "a.txt", "x\n");
        set_intent(&f.store, &a, TaskIntent::Done);
        f.wt.integrate(&root).await.unwrap();
        assert!(f.wt.still_ships(&a).await.unwrap().is_some());
        let branch = branch_of(&root);
        sh_git(f.wt.workspace(), &["merge", "-q", "--ff-only", &branch]);
        assert_eq!(f.wt.still_ships(&a).await.unwrap(), None);
    }
}
