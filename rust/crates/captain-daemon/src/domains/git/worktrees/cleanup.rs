//! Dirty checks, removal, purge and orphan scans of worktrees and plain directories (§5.9).

use std::collections::HashSet;
use std::path::Path;

use captain_core::{CleanupItemKind, CleanupJob};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::json;

use super::super::cmd::git_ok_untrimmed;
use super::forget::forget_gone;
use super::pin::refs;
use super::saved::Snapshot;
use super::state::{is_build_junk, plain_files};
use super::{
    DirtyDir, PurgeResult, SubtreeWorktrees, Worktrees, exists, filter_overrides, internal,
};

impl Worktrees {
    /// `-c` overrides that switch off every filter driver configured, for calls that only read a
    /// working tree (status). Checkout and merge keep them: they are the person's own (LFS), from
    /// the config the pin makes git read.
    pub async fn no_filters(&self, cwd: &Path) -> Vec<String> {
        let r = self
            .raw(
                cwd,
                &["config", "--name-only", "--get-regexp", "^filter\\."],
            )
            .await;
        filter_overrides(&r.stdout)
    }

    /// Uncommitted and untracked files in a worktree; empty when it is gone. Untracked build
    /// output ([`is_build_junk`]) is left out: agents that run tests leave `__pycache__/` in every
    /// Python worktree, and it must not block archiving (#253).
    pub async fn dirty_files(&self, path: &Path) -> Result<Vec<String>, CaptainError> {
        if !exists(path) {
            return Ok(Vec::new());
        }
        let mut args = self.no_filters(path).await;
        args.extend(["status", "--porcelain=v1", "-z", "--untracked-files=all"].map(str::to_owned));
        // As git wrote it: the first line can start with a space (` M README.md`), and `-z` keeps
        // names with spaces or Chinese readable instead of quoting them.
        let (args, opts) = (refs(&args), self.git_options(path));
        let out = Box::pin(git_ok_untrimmed(path, &args, &opts)).await?;
        Ok(status_files(&out))
    }

    pub async fn inspect(&self, task_ref: &str) -> Result<SubtreeWorktrees, CaptainError> {
        let recs = self.store().query(|c| c.worktrees_in_subtree(task_ref))?;
        let mut out = SubtreeWorktrees::default();
        let task = self.task(task_ref)?;
        let own = if task.no_repo {
            self.plain_dir(&task)
        } else {
            self.path_for(&task.id)
        };
        if task.parent_id.is_none() && task.no_repo && exists(Path::new(&own)) {
            out.plain = Some(DirtyDir {
                task_id: task.id.clone(),
                title: task.title.clone(),
                files: plain_files(Path::new(&own), 20),
                unpushed: false,
                path: own,
            });
        }
        let Some(first) = recs.first() else {
            return Ok(out);
        };
        // A tree has one repository (core refuses changing it once a worktree exists).
        let repo = first.repo.clone();
        out.repo = Some(repo.clone());
        let repo_p = Path::new(&repo);
        let base = self.default_ref(repo_p).await;
        // A subtask's branch merged into its parent's branch is safe to drop with it: the parent
        // keeps those commits (#255: "2 个分支未合并" after the daemon had merged both).
        let default = self.default_branch(repo_p).await;
        let mut bases = vec![base, self.remote_ref(repo_p, &default).await];
        let parent_wt = match &task.parent_id {
            Some(parent) => self.record_of(parent)?,
            None => None,
        };
        if let Some(pw) = parent_wt
            && self.branch_exists(repo_p, &pw.branch).await
        {
            bases.push(format!("refs/heads/{}", pw.branch));
        }
        for w in recs {
            if self.has_ignored(&w.task_id) {
                out.ignored.push(w.task_id.clone());
            }
            if w.removed_at.is_none() && exists(Path::new(&w.path)) {
                let mut files = self.dirty_files(Path::new(&w.path)).await?;
                let subs = self
                    .unpushed_submodules(Path::new(&w.path), &w.base_sha)
                    .await?;
                let unpushed = !subs.is_empty();
                files.extend(subs.iter().map(|s| format!("{s} (commits not pushed)")));
                if !files.is_empty() {
                    out.dirty.push(DirtyDir {
                        title: self.task(&w.task_id)?.title,
                        task_id: w.task_id.clone(),
                        path: w.path.clone(),
                        files,
                        unpushed,
                    });
                }
                out.live.push(w.clone());
            } else if let Some(kept) = self.saved_files(repo_p, &w.task_id, &w.path).await? {
                out.saved.push(kept);
                out.saved_refs.push((repo.clone(), w.task_id.clone()));
            }
            if !self.branch_exists(repo_p, &w.branch).await {
                continue;
            }
            let mut merged = false;
            for b in &bases {
                let anc = self
                    .raw(
                        repo_p,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            &format!("refs/heads/{}", w.branch),
                            b,
                        ],
                    )
                    .await;
                if anc.code == 0 {
                    merged = true;
                    break;
                }
            }
            if merged {
                out.merged.push(w.branch);
            } else {
                out.unmerged.push(w.branch);
            }
        }
        Ok(out)
    }

    /// Refuse a delete unless clean or forced (§5.9): uncommitted work is never removed silently.
    pub fn refuse_dirty(state: &SubtreeWorktrees, force: bool) -> Result<(), CaptainError> {
        if force || state.dirty.is_empty() {
            return Ok(());
        }
        Err(refused(&state.dirty))
    }

    pub(super) fn require_owned(&self, path: &Path) -> Result<(), CaptainError> {
        if self.is_owned(path) {
            Ok(())
        } else {
            Err(internal(format!(
                "{} is not under {}",
                path.display(),
                self.d.worktrees_dir.display()
            )))
        }
    }

    pub(super) async fn removed(&self, path: &Path) {
        if let Some(f) = &self.d.on_removed {
            f(path.to_path_buf()).await;
        }
    }

    /// Remove a tree's plain directory (§15.2): no git is involved, whatever encloses it.
    pub async fn remove_plain(&self, path: &Path) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        remove_all(path)?;
        self.removed(path).await;
        tracing::info!(path = %path.display(), "plain directory removed");
        Ok(())
    }

    /// The repository a task's tree works in, for showing it (task.delete --dry-run): `None` for
    /// a tree without one, or when its repository doesn't resolve.
    pub async fn repo_of_tree(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let root = self.root_of(task_id)?;
        if root.no_repo {
            return Ok(None);
        }
        if let Ok(Some(repo)) = self.tree_repo(&root) {
            return Ok(Some(repo));
        }
        Ok(self.resolve_repo(root.repo.as_deref()).await.ok())
    }

    /// A task's tree's plain directory, when the tree works in no repository; not made here.
    pub fn plain_path_of(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let root = self.root_of(task_id)?;
        Ok(root.no_repo.then(|| self.plain_dir(&root)))
    }

    /// Files under a plain directory, relative and sorted, at most `limit` (code.tree).
    #[must_use]
    pub fn list_plain(path: &Path, limit: usize) -> Vec<String> {
        plain_files(path, limit)
    }

    /// `path` is the plain directory of a tree without a repository (§15.2).
    #[must_use]
    pub fn is_plain_path(&self, path: &Path) -> bool {
        (self.is_owned(path)
            && path
                .file_name()
                .is_some_and(|n| self.is_plain_dir_of(&n.to_string_lossy())))
            || self.is_persons(path)
    }

    /// Remove one worktree directory (archive or a delete's cleanup). The branch stays.
    pub async fn remove(&self, path: &Path, force: bool) -> Result<(), CaptainError> {
        self.require_owned(path)?;
        let Some(repo) = self.repo_of_worktree(path).await? else {
            // Neither a row nor git knows it: only a directory is left.
            remove_all(path)?;
            self.removed(path).await;
            return Ok(());
        };
        let repo_p = Path::new(&repo);
        if force && !exists(&path.join(".git")) {
            // git was deleting it when it was cut off, and refuses what is left.
            remove_all(path)?;
        }
        if exists(path) {
            let p = path.to_string_lossy();
            let mut args = vec!["worktree", "remove"];
            if force {
                args.push("--force");
            }
            args.push(&p);
            let r = self.raw(repo_p, &args).await;
            if r.code != 0 && exists(path) {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!("git could not remove {p}: {}", r.stderr.trim()),
                ));
            }
        }
        forget_gone(repo_p, path)?;
        self.removed(path).await;
        tracing::info!(path = %path.display(), "worktree removed");
        Ok(())
    }

    /// Archive: every live worktree of the subtree goes; rows stay with their branches. What was
    /// uncommitted is kept (`save_dirty`) or given up by the person, so git's own check is off.
    /// Commits are kept either way.
    pub async fn remove_subtree(&self, state: &SubtreeWorktrees) -> Result<usize, CaptainError> {
        for w in &state.live {
            self.keep_commits(w).await?;
            self.remove(Path::new(&w.path), true).await?;
            self.store()
                .command_as("system", |c, ctx| c.worktree_removed(ctx, &w.task_id))?;
        }
        Ok(state.live.len())
    }

    /// The rest of a [`Self::remove_subtree`] that a daemon stop cut off, for one task.
    pub async fn finish_removing(&self, task_id: &str) -> Result<(), CaptainError> {
        let state = SubtreeWorktrees {
            live: self.record_of(task_id)?.into_iter().collect(),
            ..SubtreeWorktrees::default()
        };
        self.remove_subtree(&state).await.map(|_| ())
    }

    /// `<repo>::<branch>` from [`branch_target`], or a bare branch name of the workspace's
    /// repository.
    pub async fn delete_branch(&self, target: &str) -> Result<(), CaptainError> {
        let (repo, name) = match target.rsplit_once("::") {
            Some((r, n)) => (r.to_owned(), n),
            None => (self.repo_for(None).await?, target),
        };
        let repo_p = Path::new(&repo);
        if !self.branch_exists(repo_p, name).await {
            return Ok(());
        }
        self.g(repo_p, &["branch", "-D", name]).await?;
        self.drop_checked_of_gone(repo_p, name).await;
        Ok(())
    }

    /// Worktree and branch items of a delete's cleanup job (§5.9 step 3); files are the runs
    /// domain's.
    pub async fn purge(&self, job: &CleanupJob) -> Vec<PurgeResult> {
        let mut out = Vec::new();
        for item in &job.items {
            if item.done {
                continue;
            }
            let r = match item.kind {
                CleanupItemKind::Worktree => self.remove(Path::new(&item.target), true).await,
                CleanupItemKind::Branch => self.delete_branch(&item.target).await,
                _ => continue,
            };
            out.push(PurgeResult {
                target: item.target.clone(),
                error: r.err().map(|e| e.body.message),
            });
        }
        out
    }

    /// Remove one orphaned worktree directory, after checking again that it still is one.
    pub async fn remove_orphan(&self, path: &Path) -> Result<bool, CaptainError> {
        if !self.orphans()?.iter().any(|p| Path::new(p) == path) {
            return Ok(false);
        }
        let repo = self.repo_of_worktree(path).await?;
        if let Some(r) = &repo
            && !self.keep_uncommitted(path, Path::new(r)).await?
        {
            return Ok(false);
        }
        let p = path.to_string_lossy();
        // Registered with the repository: let git drop it; otherwise it is just a directory.
        if let Some(r) = &repo {
            self.raw(Path::new(r), &["worktree", "remove", "--force", &p])
                .await;
        }
        remove_all(path)?;
        if let Some(r) = &repo {
            forget_gone(Path::new(r), path)?;
        }
        self.removed(path).await;
        Ok(true)
    }

    /// What is uncommitted in a worktree about to go, put on a branch: its task is unknown, so nobody
    /// can have said that the work is not wanted (exploratory LD70, 12/24). `false` when it cannot be.
    async fn keep_uncommitted(&self, path: &Path, repo: &Path) -> Result<bool, CaptainError> {
        if self.dirty_files(path).await?.is_empty() {
            return Ok(true);
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let kept = "Uncommitted work in a worktree of no known task";
        let Snapshot::Commit(sha) = self.snapshot(path, kept).await? else {
            tracing::warn!(path = %path.display(), "holds work no branch can keep: not removed");
            return Ok(false);
        };
        let branch = self.keep_on_branch(&name, repo, &sha).await?;
        tracing::warn!(path = %path.display(), branch, "uncommitted work moved to a branch");
        Ok(true)
    }

    /// How many uncommitted files an orphan holds.
    pub async fn uncommitted_in(&self, path: &Path) -> usize {
        match self.repo_of_worktree(path).await {
            Ok(Some(_)) => self.dirty_files(path).await.map_or(0, |f| f.len()),
            _ => 0,
        }
    }

    /// Directories under the worktrees directory no task accounts for (§5.9 step 4). Listed,
    /// never deleted: a wrong guess would destroy work.
    pub fn orphans(&self) -> Result<Vec<String>, CaptainError> {
        let Ok(rd) = std::fs::read_dir(&self.d.worktrees_dir) else {
            return Ok(Vec::new());
        };
        let mut names: Vec<String> = rd
            .filter_map(Result::ok)
            // Only real directories: a link would hand `git worktree remove --force` and the
            // removal below a path outside the worktrees directory.
            .filter(|e| std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut known: HashSet<String> = self
            .store()
            .query(captain_core::Core::worktrees_all)?
            .into_iter()
            .filter(|w| w.removed_at.is_none())
            // By its name as well: in a Captain folder that was moved, the row has the old place.
            .flat_map(|w| [self.path_for(&w.task_id), w.path])
            .collect();
        // A trial's variants (§21.2) live beside the tasks' worktrees until pick or delete.
        known.extend(
            self.store()
                .query(|c| {
                    c.trial_list(&captain_core::domains::trials::TrialListParams::default())
                })?
                .into_iter()
                .flat_map(|t| t.variants.into_iter().map(|v| v.worktree_path)),
        );
        Ok(names
            .into_iter()
            .filter(|n| !self.is_plain_dir_of(n))
            .map(|n| (self.path_for(&n), n))
            .filter(|(p, n)| !known.contains(p) && !self.is_variants_work(n, Path::new(p)))
            .map(|(p, _)| p)
            .filter(|p| !self.is_retried(Path::new(p)))
            .collect())
    }

    /// Half-made for a task that still exists, or for a trial on it: its next start clears it, so
    /// nobody need look.
    fn is_retried(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let task = name.rsplit_once("-try-").map_or(&*name, |(t, _)| t);
        self.unfinished(path) && self.task(task).is_ok()
    }

    /// `name` is a top-level task without a repository: the directory is its tree's (§15.2).
    fn is_plain_dir_of(&self, name: &str) -> bool {
        self.task(name)
            .is_ok_and(|t| t.id == name && t.parent_id.is_none() && t.no_repo)
    }
}

/// The refusal that names what would be lost; `dirtyWorktrees` is what the app shows.
pub(super) fn refused(dirty: &[DirtyDir]) -> CaptainError {
    let paths: Vec<&str> = dirty.iter().map(|d| d.path.as_str()).collect();
    let (what, hint) = if dirty.iter().any(|d| d.unpushed) {
        (
            "have uncommitted changes, or commits in a submodule that are not pushed and would be deleted",
            "push the submodule's commits from inside it, commit or stash the rest, or pass --force to remove them anyway",
        )
    } else {
        (
            "have uncommitted changes",
            "commit or stash them, or pass --force to remove them anyway",
        )
    };
    CaptainError::new(
        ErrorCode::Forbidden,
        format!("{} worktree(s) {what}: {}", dirty.len(), paths.join(", ")),
    )
    .with_hint(hint)
    .with_data(json!({ "dirtyWorktrees": dirty }))
}

pub(super) fn remove_all(path: &Path) -> Result<(), CaptainError> {
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(internal(format!("rm {}: {e}", path.display()))),
    }
}

/// The files `git status --porcelain=v1 -z` names, build junk left out. A renamed or copied file
/// is one entry followed by its old name.
fn status_files(out: &str) -> Vec<String> {
    let mut files = Vec::new();
    let mut entries = out.split('\0');
    while let Some(e) = entries.next() {
        let (Some(state), Some(file)) = (e.get(..2), e.get(3..)) else {
            continue;
        };
        if state.contains(['R', 'C']) {
            entries.next();
        }
        if !(state == "??" && is_build_junk(file)) {
            files.push(file.to_owned());
        }
    }
    files
}
