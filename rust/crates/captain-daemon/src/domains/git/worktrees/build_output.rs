//! Build output of finished tasks. Every Rust task kept its own `target/` until it was archived,
//! about 11 GB each, and a few of them filled the Mac (#581). It is given up only once the disk
//! gets full: until then it makes a reopened task's next build fast.
//!
//! Only directories that git ignores as a whole and whose tool marked them as a cache that may be
//! deleted at any time (<https://bford.info/cachedir/>). Cargo does; `dist/` or `data/` could hold
//! anything, so they stay. Installed dependencies stay too, but share their files (`shared_deps.rs`).
//!
//! The person may be building or trying out a finished task in a terminal of their own. No run
//! says so, so a worktree that any process works in, or runs a program from, is left alone too.

use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_core::domains::runs::RunListParams;
use captain_core::domains::trials::TrialListParams;
use captain_core::{TaskIntent, TrialState, WorktreeRecord};
use captain_protocol::CaptainError;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::Worktrees;
use super::cleanup::remove_all;
use super::shared_deps::Shared;

const TAG: &str = "CACHEDIR.TAG";
const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";

/// How often a worktree that something works in is looked at before it is left alone.
const LOOKS: usize = 3;

pub(crate) fn is_marked_cache(dir: &Path) -> bool {
    std::fs::read(dir.join(TAG)).is_ok_and(|b| b.starts_with(SIGNATURE))
}

/// The folder each process works in and the program it runs, of those this user may see.
fn folders_in_use() -> Vec<PathBuf> {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        ProcessRefreshKind::new()
            .with_cwd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    let of = |p: &sysinfo::Process| [p.cwd(), p.exe()].map(|d| d.map(Path::to_owned));
    sys.processes().values().flat_map(of).flatten().collect()
}

/// Asked anew for each worktree: deleting the one before may have taken a while. More than once,
/// because what a run that just ended started may still be on its way out.
async fn is_in_use(worktree: &Path) -> Result<bool, CaptainError> {
    // The system names folders without links (`/private/var` for `/var` on macOS).
    let real = worktree
        .canonicalize()
        .unwrap_or_else(|_| worktree.to_owned());
    for look in 0..LOOKS {
        if look > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let real = real.clone();
        let used = move || folders_in_use().iter().any(|d| d.starts_with(&real));
        let used = tokio::task::spawn_blocking(used).await;
        if !used.map_err(|e| super::internal(e.to_string()))? {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Worktrees {
    /// Deletes it from the worktree of every finished task where nobody works, and shares the
    /// dependencies there; how many directories went.
    pub async fn drop_build_output(&self) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        let mut shared = Shared::default();
        for w in self.store().query(captain_core::Core::worktrees_all)? {
            let path = Path::new(&w.path);
            if w.removed_at.is_some() || !self.is_owned(path) || !path.is_dir() {
                continue;
            }
            if self.is_at_rest(&w)? && !is_in_use(path).await? && self.is_at_rest(&w)? {
                // One broken worktree must not keep the others full.
                match self.drop_build_output_in(path).await {
                    Ok(n) => dropped += n,
                    Err(e) => {
                        tracing::warn!(path = w.path, error = %e, "could not delete build output");
                    }
                }
                if let Err(e) = self.share_deps(&w.repo, path, &mut shared).await {
                    tracing::warn!(path = w.path, error = %e, "could not share dependencies");
                }
            }
        }
        dropped += self.drop_build_output_of_evals().await?;
        Ok(dropped)
    }

    /// An ended eval has one `target/` per variant until the person picks one.
    async fn drop_build_output_of_evals(&self) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        for t in self
            .store()
            .query(|c| c.trial_list(&TrialListParams::default()))?
        {
            if t.trial.state == TrialState::Running {
                continue;
            }
            for v in &t.variants {
                let path = Path::new(&v.worktree_path);
                if !self.is_owned(path) || !path.is_dir() || is_in_use(path).await? {
                    continue;
                }
                match self.drop_build_output_in(path).await {
                    Ok(n) => dropped += n,
                    Err(e) => {
                        tracing::warn!(path = v.worktree_path, error = %e, "could not delete build output");
                    }
                }
            }
        }
        Ok(dropped)
    }

    /// Asked again right before its files go: the task may have been reopened a moment ago.
    fn is_at_rest(&self, w: &WorktreeRecord) -> Result<bool, CaptainError> {
        let live = RunListParams {
            task_id: Some(w.task_id.clone()),
            live: Some(true),
            ..RunListParams::default()
        };
        self.store().query(|c| {
            let intent = c.task_row(&w.task_id)?.intent;
            Ok(matches!(intent, TaskIntent::Done | TaskIntent::Cancelled)
                && c.run_list(&live)?.items.is_empty())
        })
    }

    async fn drop_build_output_in(&self, worktree: &Path) -> Result<usize, CaptainError> {
        let mut dropped = 0;
        for dir in self.ignored_dirs(worktree).await? {
            let at = worktree.join(dir);
            if !is_marked_cache(&at) {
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

    /// What git ignores as a whole, from the top of the worktree.
    pub(super) async fn ignored_dirs(&self, worktree: &Path) -> Result<Vec<String>, CaptainError> {
        let args = ["status", "--porcelain", "-z", "--ignored=matching"];
        let listed = self.g(worktree, &args).await?;
        let ignored = listed.split('\0').filter_map(|l| l.strip_prefix("!! "));
        // Only a directory ends in a slash; a link to one does not.
        Ok(ignored
            .filter(|d| d.ends_with('/'))
            .map(str::to_owned)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;

    use super::super::tests::{Fx, fx};
    use super::*;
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

        assert_eq!(f.wt.drop_build_output().await.unwrap(), 1);
        assert!(!done_dir.join("rust/target").exists());
        for kept in ["data/set.csv", ".env", "notes.md"] {
            assert!(done_dir.join(kept).exists(), "{kept}");
        }
        for dir in [open_dir, talking_dir] {
            assert!(dir.join("rust/target/debug/app").exists());
        }
        assert_eq!(f.wt.drop_build_output().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn a_directory_in_git_stays_whatever_it_says() {
        let f = fx();
        let (id, dir) = built(&f, "t").await;
        std::fs::create_dir_all(dir.join("fixtures")).unwrap();
        let tag = std::str::from_utf8(SIGNATURE).unwrap();
        commit_file(&dir, "fixtures/CACHEDIR.TAG", tag);
        set_intent(&f.store, &id, TaskIntent::Done);
        assert_eq!(f.wt.drop_build_output().await.unwrap(), 1);
        assert!(dir.join("fixtures/CACHEDIR.TAG").exists());
    }

    #[tokio::test]
    async fn a_worktree_with_the_persons_terminal_in_it_stays() {
        let f = fx();
        let (id, dir) = built(&f, "t").await;
        set_intent(&f.store, &id, TaskIntent::Done);
        let mut shell = std::process::Command::new("sleep")
            .arg("60")
            .current_dir(dir.join("rust"))
            .spawn()
            .unwrap();
        assert_eq!(f.wt.drop_build_output().await.unwrap(), 0);
        assert!(dir.join("rust/target/debug/app").exists());
        shell.kill().unwrap();
        shell.wait().unwrap();
        assert_eq!(f.wt.drop_build_output().await.unwrap(), 1);
    }
}
