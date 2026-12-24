//! A task that waits for another starts once that one is done, but done is not merged: its PR waits
//! for a review, or Captain could not land it. The branch is then cut without that work, while the
//! brief lists it as done, and the agent built on what was not there without a word (exploratory
//! TQ35, 12/23). It is told what is missing and where it is.

use std::fmt::Write as _;
use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::{Remote, Worktrees};
use crate::domains::git::ship::again::delivered;

impl Worktrees {
    /// What the agent of `task_id` is told about finished work it waited for and does not have.
    pub async fn work_not_here(&self, repo: &Path, task_id: &str) -> Option<String> {
        let missing = match self.missing(repo, task_id).await {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "could not look for the work a task waited for");
                return None;
            }
        };
        if missing.is_empty() {
            return None;
        }
        let mut text = "Your task waited for work that is done but not merged yet, so your branch does not have it:\n".to_owned();
        for t in &missing {
            let _ = writeln!(
                text,
                "- \"{}\", on the branch {}",
                t.title,
                self.branch_of(&t.id)
            );
        }
        text.push_str("If your task builds on it, run `git merge --no-edit <that branch>` before anything else, and say so when you hand over. Do not write that work again. If your task does not need it, leave it out.");
        Some(text)
    }

    async fn missing(&self, repo: &Path, task_id: &str) -> Result<Vec<Task>, CaptainError> {
        let mine = self.branch_of(task_id);
        if !self.branch_exists(repo, &mine).await {
            return Ok(Vec::new());
        }
        // A subtask starts only once what its tree waits for is done too.
        let (mut at, mut ids) = (Some(task_id.to_owned()), Vec::new());
        while let Some(id) = at {
            let got = self.store().query(|c| c.task_get(&id))?;
            ids.extend(got.blockers);
            at = got.task.task.parent_id;
        }
        let mut out: Vec<Task> = Vec::new();
        for id in ids {
            let t = self.task(&id)?;
            let theirs = self.branch_of(&id);
            if t.intent == TaskIntent::Done
                && !out.iter().any(|o| o.id == t.id)
                && self.branch_exists(repo, &theirs).await
                && self.lacks(repo, &mine, &theirs).await?
            {
                out.push(t);
            }
        }
        Ok(out)
    }

    /// Whether `mine` is without the work of `theirs`. A squash has it under another commit.
    async fn lacks(&self, repo: &Path, mine: &str, theirs: &str) -> Result<bool, CaptainError> {
        let (m, t) = (format!("refs/heads/{mine}"), format!("refs/heads/{theirs}"));
        if self.is_ancestor(repo, &t, &m).await {
            return Ok(false);
        }
        let both = self
            .raw(repo, &["merge-tree", "--write-tree", &m, &t])
            .await;
        if both.code == 0 {
            let now = self
                .g(repo, &["rev-parse", &format!("{m}^{{tree}}")])
                .await?;
            return Ok(both.stdout.trim() != now.trim());
        }
        // They conflict: others changed the same lines since it was merged, or it never was.
        if matches!(self.remote(repo).await?, Remote::Is { .. }) {
            return Ok(!delivered(self, repo, theirs).await?);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::domains::tasks::AddDepParams;
    use captain_core::{Task, TaskIntent};
    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    /// "second" waits for "first", which is done and has one commit.
    async fn waiting(f: &Fx) -> (Task, Task) {
        let first = create(&f.store, json!({"title": "first"}));
        let second = create(&f.store, json!({"title": "second"}));
        let dep = AddDepParams {
            blocker_id: first.id.clone(),
            blocked_id: second.id.clone(),
        };
        f.store
            .command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
            .unwrap();
        let w = f.wt.ensure(&first.id).await.unwrap();
        commit_file(Path::new(&w.path), "first.txt", "1");
        set_intent(&f.store, &first.id, TaskIntent::Done);
        (first, second)
    }

    async fn told(f: &Fx, t: &Task) -> Option<String> {
        let w = f.wt.ensure(&t.id).await.unwrap();
        f.wt.work_not_here(Path::new(&w.path), &t.id).await
    }

    #[tokio::test]
    async fn work_that_is_done_but_not_merged_is_named_until_the_branch_has_it() {
        let f = fx();
        let (first, second) = waiting(&f).await;
        let part = create(&f.store, json!({"title": "part", "parentId": second.id}));
        for t in [&second, &part] {
            let text = told(&f, t).await.unwrap();
            let line = format!("- \"first\", on the branch {}\n", f.wt.branch_of(&first.id));
            assert!(text.contains(&line), "{text}");
        }
        let w = f.wt.ensure(&second.id).await.unwrap();
        let branch = f.wt.branch_of(&first.id);
        sh_git(Path::new(&w.path), &["merge", "-q", "--no-edit", &branch]);
        assert_eq!(told(&f, &second).await, None);
    }

    #[tokio::test]
    async fn squashed_work_is_there() {
        let f = fx();
        let (first, second) = waiting(&f).await;
        let branch = f.wt.branch_of(&first.id);
        sh_git(
            &f.tmp.path().join("ws"),
            &["merge", "-q", "--squash", &branch],
        );
        sh_git(
            &f.tmp.path().join("ws"),
            &["commit", "-q", "-m", "first (#1)"],
        );
        assert_eq!(told(&f, &second).await, None);
    }
}
