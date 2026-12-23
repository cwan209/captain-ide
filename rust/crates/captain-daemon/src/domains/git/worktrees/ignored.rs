//! Files git ignores, kept across an archive: a `.env` the person put into the worktree. Archiving
//! is offered as reversible, and they are in no commit, so they went with the worktree and nobody
//! was told (exploratory MR51, 12/23). They are copied beside the worktrees, not into git like the
//! other uncommitted work (`saved.rs`): often they are secrets.
//!
//! Only files ignored by themselves. A directory that is ignored as a whole (`target/`, `dist/`)
//! is a tool's output, as a rule, and can be gigabytes.

use std::path::{Path, PathBuf};

use captain_protocol::CaptainError;

use super::aside::copy;
use super::state::is_build_junk;
use super::{SubtreeWorktrees, Worktrees, internal, mkdir_private};

/// A larger one is a dataset or a dump: named in the task's log, not kept.
const MAX_FILE: u64 = 10 * 1024 * 1024;

impl Worktrees {
    fn ignored_dir(&self, task_id: &str) -> PathBuf {
        let kept = self.d.worktrees_dir.with_file_name("kept-files");
        kept.join(task_id).join("archived")
    }

    /// Copies the ignored files of every worktree that is about to go.
    pub(super) async fn keep_ignored(&self, state: &SubtreeWorktrees) -> Result<(), CaptainError> {
        for w in &state.live {
            let from = Path::new(&w.path);
            // Never finished, so the copies may not be in it yet.
            if self.unfinished(from) {
                continue;
            }
            let args = [
                "status",
                "--porcelain",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignored=matching",
            ];
            let listed = self.g(from, &args).await?;
            let to = self.ignored_dir(&w.task_id);
            drop_dir(&to)?;
            let mut large = Vec::new();
            for f in listed.split('\0').filter_map(|l| l.strip_prefix("!! ")) {
                if f.ends_with('/') || is_build_junk(f) {
                    continue;
                }
                let failed = |e: std::io::Error| internal(format!("could not keep {f}: {e}"));
                let meta = std::fs::symlink_metadata(from.join(f)).map_err(failed)?;
                if meta.len() > MAX_FILE {
                    large.push(f);
                    continue;
                }
                mkdir_private(&to)?;
                copy(&from.join(f), &to.join(f)).map_err(failed)?;
            }
            if !large.is_empty() {
                self.log_note(
                    &w.task_id,
                    format!(
                        "Archived without these files, which git ignores and which are too large to keep a copy of: {}",
                        large.join(", ")
                    ),
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn has_ignored(&self, task_id: &str) -> bool {
        self.ignored_dir(task_id).is_dir()
    }

    /// Into a worktree just made again. What is there already stays, and so must the copies then:
    /// `true` when they may go.
    pub(super) fn copy_ignored_back(&self, task_id: &str, dir: &Path) -> bool {
        let from = self.ignored_dir(task_id);
        if !from.is_dir() {
            return false;
        }
        match copy_missing(&from, dir) {
            Ok(true) => return true,
            Ok(false) => {
                tracing::warn!(task_id, kept = %from.display(), "some ignored files were there already");
            }
            Err(e) => {
                tracing::warn!(task_id, kept = %from.display(), error = %e, "ignored files not brought back");
            }
        }
        false
    }

    pub(super) fn drop_ignored(&self, task_id: &str) {
        if let Err(e) = drop_dir(&self.ignored_dir(task_id)) {
            tracing::warn!(task_id, error = %e, "kept files not removed");
        }
    }

    /// The tasks are deleted, and with them everything their archive kept.
    pub async fn drop_kept(&self, state: &SubtreeWorktrees) {
        for (repo, task) in &state.saved_refs {
            self.drop_saved(Path::new(repo), task).await;
        }
        for task_id in &state.ignored {
            self.drop_ignored(task_id);
        }
    }
}

fn drop_dir(dir: &Path) -> Result<(), CaptainError> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(internal(format!("remove {}: {e}", dir.display())))
        }
        _ => Ok(()),
    }
}

/// `false` when something was in the way of a file.
fn copy_missing(from: &Path, to: &Path) -> std::io::Result<bool> {
    let mut all = true;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let there = to.join(e.file_name());
        match std::fs::symlink_metadata(&there) {
            Err(_) => copy(&e.path(), &there)?,
            // Never through a link the branch has there: it can lead out of the worktree.
            Ok(m) if m.is_dir() && e.file_type()?.is_dir() => {
                all &= copy_missing(&e.path(), &there)?;
            }
            Ok(_) => all = false,
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::super::tests::fx;
    use crate::testkit::{commit_file, create};

    #[tokio::test]
    async fn ignored_files_come_back_with_the_worktree() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let w = f.wt.ensure(&t.id).await.unwrap();
        let p = Path::new(&w.path);
        commit_file(p, ".gitignore", ".env\n*.dump\n/out/\n");
        std::fs::create_dir_all(p.join("cfg")).unwrap();
        std::fs::create_dir_all(p.join("out")).unwrap();
        std::fs::write(p.join("cfg/.env"), "KEY=1\n").unwrap();
        std::fs::write(p.join("out/a.o"), "o").unwrap();
        let big = std::fs::File::create(p.join("db.dump")).unwrap();
        big.set_len(super::MAX_FILE + 1).unwrap();

        let state = f.wt.inspect(&t.id).await.unwrap();
        f.wt.save_dirty(&state, true).await.unwrap();
        assert!(!f.wt.has_ignored(&t.id), "a dry run keeps nothing");
        f.wt.save_dirty(&state, false).await.unwrap();
        f.wt.remove_subtree(&state).await.unwrap();
        assert!(!p.exists());
        assert!(f.wt.has_saved(&t.id).await.unwrap());
        let log = crate::domains::git::send_back::logged(&f.store, &t.id).unwrap();
        let log = log.join("\n");
        assert!(
            log.contains("too large to keep a copy of: db.dump"),
            "{log}"
        );

        f.wt.ensure(&t.id).await.unwrap();
        let env = std::fs::read_to_string(p.join("cfg/.env")).unwrap();
        assert_eq!(env, "KEY=1\n");
        assert!(!p.join("out").exists());
        assert!(!f.wt.has_ignored(&t.id), "the copy is gone");
    }
}
