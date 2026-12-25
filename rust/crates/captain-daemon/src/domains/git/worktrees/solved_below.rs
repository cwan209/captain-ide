//! Two agents solved one conflict, each in its own way, and the second result conflicted with the
//! first (real Claude, 12/25): a subtask's agent had brought the default branch in when the news
//! "the PR conflicts" went to the agent of the task above it, which knew nothing of that.

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::Worktrees;
use crate::run_control::short_id;

impl Worktrees {
    /// What the agent of `task_id` is told beside the news of a conflict with the default branch:
    /// that an open subtask's branch has it solved. `None`: none has, or git could not tell.
    pub async fn solved_below(&self, task_id: &str) -> Option<String> {
        match self.solver_below(task_id).await {
            Ok(text) => text,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "could not look for a subtask that solved a conflict");
                None
            }
        }
    }

    async fn solver_below(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let mut open = Vec::new();
        for w in self.store().query(captain_core::Core::worktrees_all)? {
            let t = self.task(&w.task_id)?;
            if t.parent_id.as_deref() == Some(task_id)
                && t.archived_at.is_none()
                && !matches!(t.intent, TaskIntent::Done | TaskIntent::Cancelled)
                // Its work goes into a PR of its own, not into this one.
                && !self.is_pr_unit(&t)?
            {
                open.push(t);
            }
        }
        if open.is_empty() {
            return Ok(None);
        }
        let Some(rec) = self.store().query(|c| c.worktree_for_task(task_id))? else {
            return Ok(None);
        };
        let repo = std::path::Path::new(&rec.repo);
        let (default, onto) = self.fetch_default(repo).await?;
        let merges = async |id: &str| {
            let tip = format!("refs/heads/{}", self.branch_of(id));
            let both = ["merge-tree", "--write-tree", &tip, &onto];
            self.raw(repo, &both).await.code
        };
        // 1 = they conflict; anything else is git not knowing one of the two.
        if merges(task_id).await != 1 {
            return Ok(None);
        }
        for t in open {
            if merges(&t.id).await == 0 {
                return Ok(Some(format!(
                    "Its open subtask {} \"{}\" has this conflict with {default} solved already, on its branch {}. Do not solve it a second time: that work comes into your branch when the subtask is done, and Quoll pushes it. Solve it yourself only if that subtask is given up.",
                    short_id(&t.id),
                    t.title,
                    self.branch_of(&t.id)
                )));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::TaskIntent;
    use serde_json::json;

    use super::super::tests::fx;
    use crate::testkit::{commit_file, create, set_intent, sh_git};

    #[tokio::test]
    async fn an_open_subtask_that_solved_the_conflict_is_named() {
        let f = fx();
        let ws = f.tmp.path().join("ws");
        let hub = f.tmp.path().join("hub.git");
        let hub = hub.to_str().unwrap();
        sh_git(&ws, &["clone", "-q", "--bare", ".", hub]);
        sh_git(&ws, &["remote", "add", "origin", hub]);
        let root = create(&f.store, json!({"title": "root"}));
        let wr = f.wt.ensure(&root.id).await.unwrap();
        commit_file(Path::new(&wr.path), "a.txt", "mine\n");
        let kid = create(&f.store, json!({"title": "kid", "parentId": root.id}));
        let wk = f.wt.ensure(&kid.id).await.unwrap();
        let dir = Path::new(&wk.path);
        assert_eq!(f.wt.solved_below(&root.id).await, None, "no conflict");

        commit_file(&ws, "a.txt", "theirs\n");
        sh_git(&ws, &["push", "-q", "origin", "HEAD:main"]);
        assert_eq!(f.wt.solved_below(&root.id).await, None, "nobody solved it");

        // `ours` stands for a solution by hand.
        let main = sh_git(&ws, &["rev-parse", "HEAD"]);
        sh_git(dir, &["merge", "-q", "--no-edit", "-X", "ours", &main]);
        let told = f.wt.solved_below(&root.id).await.unwrap();
        assert!(
            told.contains("\"kid\"") && told.contains(&f.wt.branch_of(&kid.id)),
            "{told}"
        );

        set_intent(&f.store, &kid.id, TaskIntent::Cancelled);
        assert_eq!(f.wt.solved_below(&root.id).await, None, "given up");
    }
}
