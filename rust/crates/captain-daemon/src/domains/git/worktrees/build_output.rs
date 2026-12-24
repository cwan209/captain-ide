//! Build output of finished tasks. Every Rust task kept its own `target/` until it was archived,
//! about 11 GB each, and a few of them filled the Mac (#581). It is given up only once the disk
//! gets full: until then it makes a reopened task's next build fast.
//!
//! Only directories that git ignores as a whole and whose tool marked them as a cache that may be
//! deleted at any time (<https://bford.info/cachedir/>). Cargo does; `dist/` or `data/` could hold
//! anything, so they stay.

use std::path::Path;

use captain_core::domains::runs::RunListParams;
use captain_core::domains::trials::TrialListParams;
use captain_core::{TaskIntent, TrialState};
use captain_protocol::CaptainError;

use super::Worktrees;
use super::cleanup::remove_all;
use crate::domains::verify::in_flight::InFlightFile;

const TAG: &str = "CACHEDIR.TAG";
const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

fn is_marked_cache(dir: &Path) -> bool {
    std::fs::read(dir.join(TAG)).is_ok_and(|b| b.starts_with(SIGNATURE))
}

impl Worktrees {
    /// Deletes it from the worktrees of every finished task and every ended eval where nobody
    /// works; how many directories went.
    pub async fn drop_build_output(&self, home: &Path) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        for (task_id, path, trial) in self.build_places()? {
            let path = Path::new(&path);
            if !self.is_owned(path) || !path.is_dir() {
                continue;
            }
            if self.is_at_rest(home, &task_id, trial.as_deref())? {
                // One broken worktree must not keep the others full.
                match self.drop_build_output_in(path).await {
                    Ok(n) => dropped += n,
                    Err(e) => {
                        tracing::warn!(path = %path.display(), error = %e, "could not delete build output");
                    }
                }
            }
        }
        Ok(dropped)
    }

    /// Task, worktree and, where it is a variant's, the eval. An eval that waits for a pick has one
    /// `target/` per variant.
    fn build_places(&self) -> Result<Vec<(String, String, Option<String>)>, CaptainError> {
        self.store().query(|c| {
            let tasks = c.worktrees_all()?.into_iter();
            let mut all: Vec<_> = tasks
                .filter(|w| w.removed_at.is_none())
                .map(|w| (w.task_id, w.path, None))
                .collect();
            for t in c.trial_list(&TrialListParams::default())? {
                let (task, id) = (t.trial.task_id, t.trial.id);
                let of_it = |path| (task.clone(), path, Some(id.clone()));
                all.extend(t.variants.into_iter().map(|v| of_it(v.worktree_path)));
            }
            Ok(all)
        })
    }

    /// Asked right before its files go: the task may have been reopened a moment ago.
    fn is_at_rest(
        &self,
        home: &Path,
        task_id: &str,
        trial: Option<&str>,
    ) -> Result<bool, CaptainError> {
        // The person can have a done task checked again: its commands build and test there, and no
        // run says so.
        let checks = InFlightFile::new(home).load();
        if checks.contains_key(task_id) {
            return Ok(false);
        }
        let live = RunListParams {
            task_id: Some(task_id.to_owned()),
            live: Some(true),
            ..RunListParams::default()
        };
        self.store().query(|c| {
            let over = match trial {
                Some(id) => c.trial_get(id)?.trial.state != TrialState::Running,
                None => matches!(
                    c.task_row(task_id)?.intent,
                    TaskIntent::Done | TaskIntent::Cancelled
                ),
            };
            Ok(over && c.run_list(&live)?.items.is_empty())
        })
    }

    async fn drop_build_output_in(&self, worktree: &Path) -> Result<usize, CaptainError> {
        let args = ["status", "--porcelain", "-z", "--ignored=matching"];
        let listed = self.g(worktree, &args).await?;
        let mut dropped = 0;
        // Only a directory ends in a slash; a link to one does not.
        for dir in listed.split('\0').filter_map(|l| l.strip_prefix("!! ")) {
            let at = worktree.join(dir);
            if !dir.ends_with('/') || !is_marked_cache(&at) {
                continue;
            }
            let gone = at.clone();
            tokio::task::spawn_blocking(move || remove_all(&gone))
                .await
                .map_err(|e| super::internal(e.to_string()))??;
            tracing::info!(path = %at.display(), "the disk is almost full: build output of a finished task deleted");
            dropped += 1;
        }
        Ok(dropped)
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use super::*;
    use crate::domains::verify::in_flight::Saved;
    use crate::testkit::{commit_file, create, live_run, set_intent};

    /// A task whose worktree has what a build leaves, and other ignored files.
    async fn built(f: &Fx, title: &str) -> (String, PathBuf) {
        let id = create(&f.store, json!({"title": title})).id;
        let dir = PathBuf::from(f.wt.ensure(&id).await.unwrap().path);
        commit_file(&dir, ".gitignore", "target/\ndata/\n.env\n");
        let put = |file: &str, text: &[u8]| {
            let at = dir.join(file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, text).unwrap();
        };
        put("rust/target/CACHEDIR.TAG", SIGNATURE);
        put("rust/target/debug/app", b"x");
        put("data/set.csv", b"x");
        put(".env", b"KEY=1");
        put("notes.md", b"not committed");
        (id, dir)
    }

    #[tokio::test]
    async fn only_marked_caches_of_finished_tasks_go() {
        let f = fx();
        let (done, done_dir) = built(&f, "done").await;
        let (_, open_dir) = built(&f, "open").await;
        let (talking, talking_dir) = built(&f, "talking").await;
        set_intent(&f.store, &done, TaskIntent::Done);
        set_intent(&f.store, &talking, TaskIntent::Done);
        live_run(&f.store, Some(&talking), captain_core::RunRole::Worker);

        assert_eq!(f.wt.drop_build_output(&f.rt.config.home).await.unwrap(), 1);
        assert!(!done_dir.join("rust/target").exists());
        for kept in ["data/set.csv", ".env", "notes.md"] {
            assert!(done_dir.join(kept).exists(), "{kept}");
        }
        for dir in [open_dir, talking_dir] {
            assert!(dir.join("rust/target/debug/app").exists());
        }
        assert_eq!(f.wt.drop_build_output(&f.rt.config.home).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_done_task_that_is_checked_again_keeps_it() {
        let f = fx();
        let (id, dir) = built(&f, "t").await;
        set_intent(&f.store, &id, TaskIntent::Done);
        let home = &f.rt.config.home;
        let checks = InFlightFile::new(home);
        checks.set(&id, Saved::default());
        assert_eq!(f.wt.drop_build_output(home).await.unwrap(), 0);
        assert!(dir.join("rust/target/debug/app").exists());
        checks.forget(&id);
        assert_eq!(f.wt.drop_build_output(home).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn a_directory_in_git_stays_whatever_it_says() {
        let f = fx();
        let (id, dir) = built(&f, "t").await;
        std::fs::create_dir_all(dir.join("fixtures")).unwrap();
        let tag = std::str::from_utf8(SIGNATURE).unwrap();
        commit_file(&dir, "fixtures/CACHEDIR.TAG", tag);
        set_intent(&f.store, &id, TaskIntent::Done);
        assert_eq!(f.wt.drop_build_output(&f.rt.config.home).await.unwrap(), 1);
        assert!(dir.join("fixtures/CACHEDIR.TAG").exists());
    }
}
