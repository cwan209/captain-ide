//! Uncommitted work kept across an archive (§5.9, Luke 12/22: archiving refused with a path and
//! `--force`). Before the worktree goes, what is uncommitted in it becomes a commit under
//! `refs/captain/saved/<task>`: no branch, so it is never pushed or merged. When the worktree is
//! made again (unarchive, a new run) it comes back as uncommitted changes and the ref goes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_core::domains::worktrees::CommitsChangedParams;
use captain_protocol::CaptainError;

use super::super::cmd::{GitOptions, git_ok};
use super::cleanup::refused;
use super::pin::refs;
use super::state::is_build_junk;
use super::{DirtyDir, SubtreeWorktrees, Worktrees, internal};

/// Hashing what an agent left (a dataset, a build directory) can outlast the usual limit.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(300);

const KEPT: &str = "Uncommitted work kept when the task was archived";

#[must_use]
pub(super) fn saved_ref(task_id: &str) -> String {
    format!("refs/captain/saved/{task_id}")
}

/// A ref written by [`Worktrees::save_dirty`], for taking it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    repo: PathBuf,
    task_id: String,
}

pub(super) enum Snapshot {
    Commit(String),
    /// Work a commit cannot hold: a repository inside the worktree, or a changed submodule.
    Unsaveable,
}

/// What a worktree held at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilesNow {
    /// The same for the same files: committing them leaves it as it is.
    pub id: String,
    pub commit: String,
    /// Nothing uncommitted.
    pub clean: bool,
}

impl Worktrees {
    /// Keep the uncommitted work of every dirty worktree; refused, naming them, when some of it
    /// cannot be kept. With `dry_run` only the check is done.
    pub async fn save_dirty(
        &self,
        state: &SubtreeWorktrees,
        dry_run: bool,
    ) -> Result<Vec<Saved>, CaptainError> {
        let mut snaps = Vec::new();
        let mut unsaveable = Vec::new();
        for d in &state.dirty {
            let Some(w) = state.live.iter().find(|w| w.path == d.path) else {
                continue;
            };
            if d.unpushed {
                unsaveable.push(d.clone());
                continue;
            }
            match self.snapshot(Path::new(&d.path), KEPT).await? {
                Snapshot::Commit(sha) => snaps.push((w, sha)),
                Snapshot::Unsaveable => unsaveable.push(d.clone()),
            }
        }
        if !unsaveable.is_empty() {
            return Err(refused(&unsaveable));
        }
        let mut out = Vec::new();
        if dry_run {
            return Ok(out);
        }
        self.keep_ignored(state).await?;
        for (w, sha) in snaps {
            let repo = Path::new(&w.repo);
            // One already there was never brought back: it is somebody's work too.
            self.set_aside(&w.task_id, repo).await?;
            self.g(repo, &["update-ref", &saved_ref(&w.task_id), &sha])
                .await?;
            out.push(Saved {
                repo: repo.to_path_buf(),
                task_id: w.task_id.clone(),
            });
        }
        Ok(out)
    }

    /// The archive did not happen: the worktrees still hold the work.
    pub async fn unsave(&self, saved: &[Saved]) {
        for s in saved {
            self.drop_saved(&s.repo, &s.task_id).await;
        }
    }

    pub async fn drop_saved(&self, repo: &Path, task_id: &str) {
        let _ = self
            .raw(repo, &["update-ref", "-d", &saved_ref(task_id)])
            .await;
    }

    async fn saved_sha(&self, repo: &Path, task_id: &str) -> Option<String> {
        let r = self
            .raw(
                repo,
                &["rev-parse", "--verify", "--quiet", &saved_ref(task_id)],
            )
            .await;
        let sha = r.stdout.trim();
        (r.code == 0 && !sha.is_empty()).then(|| sha.to_owned())
    }

    /// The task is archived with uncommitted work kept.
    pub async fn has_saved(&self, task_id: &str) -> Result<bool, CaptainError> {
        if self.has_ignored(task_id) {
            return Ok(true);
        }
        Ok(match self.record_of(task_id)? {
            Some(r) => self.saved_sha(Path::new(&r.repo), task_id).await.is_some(),
            None => false,
        })
    }

    /// What is kept for a task whose worktree is gone, as [`Worktrees::inspect`] lists it.
    pub(super) async fn saved_files(
        &self,
        repo: &Path,
        task_id: &str,
        path: &str,
    ) -> Result<Option<DirtyDir>, CaptainError> {
        let Some(sha) = self.saved_sha(repo, task_id).await else {
            return Ok(None);
        };
        let parent = format!("{sha}^");
        let args = ["diff-tree", "-r", "-z", "--name-only", &parent, &sha];
        let files = self.g(repo, &args).await?;
        Ok(Some(DirtyDir {
            title: self.task(task_id)?.title,
            task_id: task_id.to_owned(),
            path: path.to_owned(),
            files: files
                .split('\0')
                .filter(|f| !f.is_empty())
                .map(str::to_owned)
                .collect(),
            unpushed: false,
        }))
    }

    /// The files in `dir`, committed or not. `None` where git cannot say.
    pub async fn files_now(&self, dir: &Path) -> Option<FilesNow> {
        let Ok(Snapshot::Commit(sha)) = self.snapshot(dir, "files").await else {
            return None;
        };
        let args = ["rev-parse", &format!("{sha}^{{tree}}"), &format!("{sha}^")];
        let out = self.g(dir, &args).await.ok()?;
        let (id, commit) = out.split_once('\n')?;
        let changed = self.g(dir, &["diff-tree", "--name-only", commit, id]).await;
        Some(FilesNow {
            id: id.to_owned(),
            commit: commit.trim().to_owned(),
            clean: changed.ok()?.trim().is_empty(),
        })
    }

    /// Commits the worktree's uncommitted files without touching its index, HEAD or files.
    pub(super) async fn snapshot(
        &self,
        dir: &Path,
        message: &str,
    ) -> Result<Snapshot, CaptainError> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let index = self.g(dir, &args).await?;
        let tmp = tempfile::tempdir().map_err(|e| internal(format!("temporary directory: {e}")))?;
        let copy = tmp.path().join("index");
        // A copy, not a fresh index: its stat data is what keeps unchanged files from being read
        // again (and a large-file pointer from being taken for a change).
        std::fs::copy(&index, &copy).map_err(|e| internal(format!("read {index}: {e}")))?;
        let opts = GitOptions {
            index: Some(copy),
            timeout: Some(SNAPSHOT_TIMEOUT),
            ..self.git_options(dir)
        };
        // No filter driver runs, here or when the work comes back: the bytes are kept as they are.
        let mut raw_bytes = self.no_filters(dir).await;
        raw_bytes.extend(["-c", "core.autocrlf=false", "--literal-pathspecs"].map(str::to_owned));
        let git = async |args: &[&str]| -> Result<String, CaptainError> {
            let mut all = refs(&raw_bytes);
            all.extend(args);
            Ok(Box::pin(git_ok(dir, &all, &opts)).await?)
        };

        git(&["add", "-u"]).await?;
        let others = git(&["ls-files", "-z", "--others", "--exclude-standard"]).await?;
        let new: Vec<&str> = others
            .split('\0')
            .filter(|p| !p.is_empty() && !is_build_junk(p))
            .collect();
        // git lists a repository inside the worktree as one directory, and would keep only its
        // commit id.
        if new.iter().any(|p| p.ends_with('/')) {
            return Ok(Snapshot::Unsaveable);
        }
        for chunk in new.chunks(200) {
            let mut args = vec!["add", "--"];
            args.extend(chunk);
            git(&args).await?;
        }
        let tree = git(&["write-tree"]).await?;
        let changed = git(&["diff-tree", "-r", "--raw", "HEAD", &tree]).await?;
        // A submodule's commits and changes live in the worktree's own git directory.
        let left = git(&["diff-files", "--name-only"]).await?;
        if changed.lines().any(|l| l.contains("160000")) || !left.is_empty() {
            return Ok(Snapshot::Unsaveable);
        }
        let sha = git(&[
            // The person may have no identity configured, and this commit is never published.
            "-c",
            "user.name=Captain",
            "-c",
            "user.email=captain@localhost",
            "commit-tree",
            &tree,
            "-p",
            "HEAD",
            "-m",
            message,
        ])
        .await?;
        Ok(Snapshot::Commit(sha))
    }

    /// Puts kept work back into a worktree just made again. It never fails the worktree: work
    /// that no longer fits the branch goes to a branch of its own, and the task's log says so.
    ///
    /// The worktree counts as made only with the work in it, and what was kept goes only after
    /// that: a daemon killed in between left a worktree without the work, and the next agent went
    /// on in it (exploratory test 12/23). Now that worktree is made again, or already whole.
    pub(super) async fn bring_back(
        &self,
        task_id: &str,
        dir: &Path,
        repo: &Path,
    ) -> Result<(), CaptainError> {
        let ignored = self.copy_ignored_back(task_id, dir);
        let saved = self.saved_sha(repo, task_id).await;
        let applied = match &saved {
            Some(sha) => Some(self.apply(dir, sha).await),
            None => None,
        };
        self.made(dir)?;
        if ignored {
            self.drop_ignored(task_id);
        }
        match applied {
            None => return Ok(()),
            Some(Ok(true)) => {
                self.drop_saved(repo, task_id).await;
                self.tell_changed(task_id);
                tracing::info!(task_id, "uncommitted work brought back");
                return Ok(());
            }
            Some(Ok(false)) => {}
            Some(Err(e)) => {
                tracing::warn!(task_id, error = %e, "uncommitted work not brought back");
            }
        }
        if let Err(e) = self.set_aside(task_id, repo).await {
            tracing::error!(task_id, error = %e, "uncommitted work is still under its ref");
        }
        Ok(())
    }

    /// The unarchive's own event came before the files did: without this one, an open code tab
    /// kept a list without them.
    fn tell_changed(&self, task_id: &str) {
        let p = CommitsChangedParams {
            task_id: task_id.to_owned(),
            added: 0,
        };
        let told = self
            .store()
            .command_as("system", |c, ctx| c.task_commits_changed(ctx, &p));
        if let Err(e) = told {
            tracing::warn!(task_id, error = %e, "clients not told of work brought back");
        }
    }

    /// `false` when the branch moved while the task was archived.
    async fn apply(&self, dir: &Path, sha: &str) -> Result<bool, CaptainError> {
        let head = self.g(dir, &["rev-parse", "HEAD"]).await?;
        let base = self.g(dir, &["rev-parse", &format!("{sha}^")]).await?;
        if head != base {
            return Ok(false);
        }
        let mut raw_bytes = self.no_filters(dir).await;
        raw_bytes.extend(["-c", "core.autocrlf=false"].map(str::to_owned));
        for args in [
            &["read-tree", "-m", "-u", "HEAD", sha][..],
            // Uncommitted again, not staged.
            &["reset", "-q"],
        ] {
            let mut all = refs(&raw_bytes);
            all.extend(args);
            self.g(dir, &all).await?;
        }
        Ok(true)
    }

    /// Moves kept work to a branch the person can find, when there is any.
    async fn set_aside(&self, task_id: &str, repo: &Path) -> Result<(), CaptainError> {
        let Some(sha) = self.saved_sha(repo, task_id).await else {
            return Ok(());
        };
        let branch = self.keep_on_branch(task_id, repo, &sha).await?;
        self.drop_saved(repo, task_id).await;
        tracing::warn!(task_id, branch, "uncommitted work moved to a branch");
        self.log_note(
            task_id,
            format!(
                "Uncommitted work from before the task was archived could not be put back into its worktree. It is on branch {branch}."
            ),
        )
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests;
