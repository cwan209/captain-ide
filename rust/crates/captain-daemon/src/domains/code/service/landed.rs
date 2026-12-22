//! What the diff of a branch that is merged already is compared with.

use captain_core::domains::worktrees::WorktreeRecord;
use captain_protocol::CaptainError;

use super::Code;

impl Code {
    /// What a merged branch is compared with. In its parent it is a merge commit. A whole tree
    /// lands on the default branch by fast-forward (`git/land.rs`), with no commit of its own:
    /// `^1` there showed only the last subtask's files (Mac mini 12/22).
    pub(super) fn merged_base(
        &self,
        rec: &WorktreeRecord,
        head: &str,
    ) -> Result<String, CaptainError> {
        let task = self.store.query(|c| c.task_get(&rec.task_id))?.task.task;
        Ok(if task.parent_id.is_none() {
            rec.base_sha.clone()
        } else {
            format!("{head}^1")
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use captain_core::TaskIntent;
    use captain_core::domains::worktrees::MergedParams;
    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create, set_intent, sh_git};

    #[tokio::test]
    async fn a_tree_that_landed_still_shows_every_file() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"})).id;
        for (title, file) in [("a", "a.txt"), ("b", "b.txt")] {
            let id = create(&h.store, json!({"title": title, "parentId": root})).id;
            let w = h.domains.worktrees.ensure(&id).await.unwrap();
            commit_file(Path::new(&w.path), file, "x\n");
            h.domains.worktrees.scan_commits(&id, None).await.unwrap();
            set_intent(&h.store, &id, TaskIntent::Done);
            h.domains.worktrees.integrate(&root).await.unwrap();
        }
        let own = h
            .store
            .query(|c| c.worktree_for_task(&root))
            .unwrap()
            .unwrap();
        let head = sh_git(Path::new(&own.repo), &["rev-parse", &own.branch]);
        // What `ship.rs` records after the fast-forward.
        let p = MergedParams {
            task_id: root.clone(),
            merged_sha: head,
        };
        h.store
            .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))
            .unwrap();
        let d = h.ok("code.diff", json!({"taskId": root})).await;
        let files: Vec<&str> = d["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["path"].as_str())
            .collect();
        assert_eq!(files, ["a.txt", "b.txt"], "{d}");
    }
}
