//! `git.integration: "direct"`: every subtask's PR goes against the default branch. A tree takes
//! that from the setting once, as its own `prPerSubtask`, when its first worktree is made, and
//! keeps it. Read at each step instead, the setting left finished subtasks on local branches
//! nobody pushed, under a task that showed done; so did changing it halfway (exploratory 12/23).

use captain_core::{Core, TaskPatch, UpdateParams};
use captain_protocol::CaptainError;

use super::{IntegrationMode, Worktrees};

/// Somebody else may change the task between the read and the write.
const TRIES: usize = 3;

impl Worktrees {
    /// Before `task_id`'s worktree is made. A tree whose subtasks have branches stays as it is.
    pub(super) fn settle_direct(&self, task_id: &str) -> Result<(), CaptainError> {
        if self.mode() != IntegrationMode::Direct {
            return Ok(());
        }
        for left in (0..TRIES).rev() {
            let root = self.root_of(task_id)?;
            if root.pr_per_subtask.is_some() {
                return Ok(());
            }
            let made = self
                .store()
                .query(|c: &Core| c.worktrees_in_subtree(&root.id))?;
            if made.iter().any(|w| w.task_id != root.id) {
                return Ok(());
            }
            let p = UpdateParams {
                id: root.id,
                expect_version: root.version,
                patch: TaskPatch {
                    pr_per_subtask: Some(true),
                    ..TaskPatch::default()
                },
            };
            match self
                .store()
                .command_as("system", |c, ctx| c.task_update(ctx, &p))
            {
                Err(e) if left == 0 => return Err(e),
                Err(_) => {}
                Ok(_) => return Ok(()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use captain_core::{Task, TaskIntent};
    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::{WorktreeDeps, branch_of};
    use crate::store::Store;
    use crate::testkit::{commit_file, create, init_repo, set_intent, sh_git};

    struct Fx {
        _dir: tempfile::TempDir,
        store: Arc<Store>,
        ws: std::path::PathBuf,
        wt: Arc<Worktrees>,
        direct: Arc<AtomicBool>,
    }

    /// The setting can be changed under a running tree.
    fn fx(direct: bool) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        // A repository with somewhere to open PRs.
        sh_git(
            &ws,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        );
        let store = crate::testkit::store(&crate::testkit::runtime());
        let direct = Arc::new(AtomicBool::new(direct));
        let read = Arc::clone(&direct);
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: ws.clone(),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: Some(Arc::new(move || {
                if read.load(Ordering::SeqCst) {
                    IntegrationMode::Direct
                } else {
                    IntegrationMode::Tree
                }
            })),
        });
        Fx {
            _dir: dir,
            store,
            ws,
            wt,
            direct,
        }
    }

    impl Fx {
        fn task(&self, id: &str) -> Task {
            self.store.query(|c| c.task_get(id)).unwrap().task.task
        }

        /// A finished subtask with one commit.
        async fn finished(&self, root: &Task, title: &str) -> Task {
            let t = create(&self.store, json!({"title": title, "parentId": root.id}));
            let w = self.wt.ensure(&t.id).await.unwrap();
            commit_file(Path::new(&w.path), &format!("{title}.txt"), "x\n");
            set_intent(&self.store, &t.id, TaskIntent::Done);
            t
        }

        fn files(&self, root: &Task) -> String {
            let branch = branch_of(&root.id);
            sh_git(&self.ws, &["ls-tree", "--name-only", &branch])
        }
    }

    #[tokio::test]
    async fn a_direct_tree_gets_one_pr_per_subtask_and_keeps_it() {
        let f = fx(true);
        let root = create(&f.store, json!({"title": "root"}));
        let a = f.finished(&root, "a").await;
        assert_eq!(f.task(&root.id).pr_per_subtask, Some(true));
        assert!(f.wt.is_pr_unit(&f.task(&a.id)).unwrap());
        f.direct.store(false, Ordering::SeqCst);
        let b = f.finished(&root, "b").await;
        assert!(f.wt.is_pr_unit(&f.task(&b.id)).unwrap());
    }

    #[tokio::test]
    async fn a_tree_that_started_before_the_setting_changed_stays_whole() {
        let f = fx(false);
        let root = create(&f.store, json!({"title": "root"}));
        f.finished(&root, "a").await;
        f.direct.store(true, Ordering::SeqCst);
        f.finished(&root, "b").await;
        assert_eq!(f.task(&root.id).pr_per_subtask, None);
        assert_eq!(f.wt.integrate(&root.id).await.unwrap(), []);
        let files = f.files(&root);
        assert!(
            files.contains("a.txt") && files.contains("b.txt"),
            "{files}"
        );
    }

    #[tokio::test]
    async fn a_choice_made_on_the_task_wins() {
        let f = fx(true);
        let root = create(&f.store, json!({"title": "root", "prPerSubtask": false}));
        f.finished(&root, "a").await;
        assert_eq!(f.task(&root.id).pr_per_subtask, Some(false));
    }
}
