//! Model trials (§21.2, §21.6): variant worktrees beside the tasks', and the pick that makes one
//! of them a task's own.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use captain_core::{RecordWorktreeParams, TrialState};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::json;

use super::pin::{check_registered, check_registered_as, pin_repo, pin_worktree, pin_worktree_as};
use super::saved::Snapshot;
use super::{
    EnsuredWorktree, OnBranch, Worktrees, is_trial_branch, lock_for, same_path, validation,
};
use crate::domains::git::cmd::{GitOptions, GitPin, git_ok};

fn cleaned_up(branch: &str) -> CaptainError {
    CaptainError::new(
        ErrorCode::Conflict,
        format!("branch {branch} is gone: its variant was cleaned up"),
    )
}

impl Worktrees {
    /// The admin name (`<task>-try-<k>`) of the variant whose worktree a pick moved to `path`, the
    /// task's own place. From git's registration, not from the trial's state: a pick cut between
    /// the move and its record has moved it all the same.
    pub(super) fn moved_variant_name(
        &self,
        task_id: &str,
        repo: &Path,
        path: &Path,
    ) -> Option<OsString> {
        let trials = self.store().query(|c| c.trials_of_task(task_id)).ok()?;
        trials
            .iter()
            .flat_map(|t| &t.variants)
            // The directory's own name: a later trial numbers its worktrees past earlier ones.
            .filter_map(|v| Path::new(&v.worktree_path).file_name())
            .find(|n| check_registered_as(path, repo, n).is_ok())
            .map(OsString::from)
    }

    /// The task's directory `path` came from a trial of the task `name`, also when the pick that
    /// put it there never got recorded: work, not a leftover to offer for deletion.
    pub(super) fn is_variants_work(&self, name: &str, path: &Path) -> bool {
        let tried = self
            .store()
            .query(|c| c.trials_of_task(name))
            .is_ok_and(|t| !t.is_empty());
        tried
            && self.repo_of_trials(name).is_some_and(|r| {
                let repo = Path::new(&r);
                check_registered(path, repo).is_ok()
                    || self.moved_variant_name(name, repo, path).is_some()
            })
    }

    /// The branch git has checked out in the worktree at `path`, asked of the repository: `path`
    /// may not be recorded yet, and its own files are never trusted.
    async fn branch_at(&self, repo: &Path, path: &Path) -> Option<String> {
        let list = self.raw(repo, &["worktree", "list", "--porcelain"]).await;
        list.stdout.split("\n\n").find_map(|w| {
            let at = w.lines().next()?.strip_prefix("worktree ")?;
            same_path(Path::new(at), path).then_some(())?;
            let branch = w.lines().find_map(|l| l.strip_prefix("branch "))?;
            branch.strip_prefix("refs/heads/").map(str::to_owned)
        })
    }

    /// An earlier pick of this variant got as far as putting its work in the task's place, and was
    /// cut before that was recorded.
    pub async fn is_half_adopted(
        &self,
        task_id: &str,
        from_branch: &str,
    ) -> Result<bool, CaptainError> {
        let repo = match self.record_of(task_id)? {
            Some(r) => r.repo,
            None => self.repo_for(Some(task_id)).await?,
        };
        let repo = Path::new(&repo);
        let Some(here) = self
            .branch_at(repo, Path::new(&self.path_for(task_id)))
            .await
        else {
            return Ok(false);
        };
        if here == from_branch {
            return Ok(true);
        }
        if here != self.branch_for(task_id, repo).await?
            || self.branch_exists(repo, from_branch).await
        {
            return Ok(false);
        }
        // Renamed already, or the variant's branch is just gone and this is the task's own work: a
        // first pick moves the variant's directory, which git goes on calling by its first name.
        // A re-pick makes it anew, and only a picked trial has one.
        let place = PathBuf::from(self.path_for(task_id));
        let moved = self.moved_variant_name(task_id, repo, &place);
        let picked_before = self.store().query(|c| c.trials_of_task(task_id))?;
        Ok(
            moved.is_some_and(|n| from_branch.ends_with(&*n.to_string_lossy()))
                || picked_before
                    .iter()
                    .any(|t| t.trial.state == TrialState::Picked),
        )
    }

    /// The repository of the trial variant whose worktree `name` (`<task>-try-<k>`) is at `path`:
    /// the task's recorded one, else its tree's as configured. Never read from the directory.
    pub(super) fn trial_variant_repo(&self, name: &str, path: &Path) -> Option<String> {
        let (task_id, k) = name.rsplit_once("-try-")?;
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let trials = self.store().query(|c| c.trials_of_task(task_id)).ok()?;
        let known = trials
            .iter()
            .flat_map(|t| &t.variants)
            .any(|v| Path::new(&v.worktree_path) == path);
        if !known {
            return None;
        }
        self.repo_of_trials(task_id)
    }

    /// The repository the task's trials work in.
    fn repo_of_trials(&self, task_id: &str) -> Option<String> {
        if let Ok(Some(rec)) = self.record_of(task_id) {
            return Some(rec.repo);
        }
        let root = self.root_of(task_id).ok()?;
        if root.no_repo {
            return None;
        }
        let dir = match root.repo.as_deref() {
            None => self.d.workspace.clone(),
            Some(r) if r.starts_with('/') => PathBuf::from(r),
            Some(r) => self.d.workspace.join(r),
        };
        pin_repo(&dir).ok()?;
        Some(dir.to_string_lossy().into_owned())
    }

    /// Refuses a variant whose branch is gone.
    pub async fn variant_exists(&self, task_id: &str, branch: &str) -> Result<(), CaptainError> {
        let repo = match self.record_of(task_id)? {
            Some(r) => r.repo,
            None => self.repo_for(Some(task_id)).await?,
        };
        if self.branch_exists(Path::new(&repo), branch).await {
            Ok(())
        } else {
            Err(cleaned_up(branch))
        }
    }

    /// Whether the variant holds no work at all, neither in its worktree nor on its branch. False
    /// when that cannot be told.
    pub async fn variant_is_empty(
        &self,
        task_id: &str,
        dir: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<bool, CaptainError> {
        let repo = match self.record_of(task_id)? {
            Some(r) => r.repo,
            None => self.repo_for(Some(task_id)).await?,
        };
        let range = format!("{base_sha}...refs/heads/{branch}");
        let on_branch = self
            .raw(Path::new(&repo), &["diff", "--name-only", &range])
            .await;
        let none = |out: &str| !out.lines().any(|l| !super::is_build_junk(l));
        if on_branch.code != 0 || !none(&on_branch.stdout) {
            return Ok(false);
        }
        if !self.is_worktree(dir).await {
            return Ok(true);
        }
        let known = self.raw(dir, &["diff", "--quiet", base_sha]).await.code;
        Ok(known <= 1 && self.diff_size(dir, base_sha).await.0 == 0)
    }

    /// Puts everything in a variant's worktree on its branch, uncommitted files too, so that the
    /// directory can go. False when some of it can't be: a repository inside it, commits of a
    /// submodule that are not pushed, or a HEAD that left the branch behind.
    pub async fn keep_on_own_branch(
        &self,
        dir: &Path,
        branch: &str,
        base_sha: &str,
    ) -> Result<bool, CaptainError> {
        if !self.unpushed_submodules(dir, base_sha).await?.is_empty() {
            return Ok(false);
        }
        // Somebody's branch checked out there is not the variant's work (exploratory G35).
        let (OnBranch::Yes | OnBranch::Moved(_)) = self.settle(dir, dir, branch, base_sha).await?
        else {
            return Ok(false);
        };
        let work = if self.dirty_files(dir).await?.is_empty() {
            self.g(dir, &["rev-parse", "HEAD"]).await?
        } else {
            let message = "Uncommitted work of the eval run (committed by Quoll)";
            match self.snapshot(dir, message).await? {
                Snapshot::Commit(sha) => sha,
                Snapshot::Unsaveable => return Ok(false),
            }
        };
        let tip = format!("refs/heads/{branch}");
        if !self.is_ancestor(dir, &tip, &work).await {
            return Ok(false);
        }
        self.g(dir, &["update-ref", &tip, &work]).await?;
        Ok(true)
    }

    /// Trial pick (§21.6): the picked variant's work becomes the task's own. Its worktree moves to
    /// the task's path (or is re-made there from its branch when it was already removed) and its
    /// branch is renamed to the task's, so integration, the code view and shipping see an
    /// ordinary task. A task worktree or branch that holds work of its own is never replaced.
    /// Repeating a pick that already went through changes nothing.
    pub async fn adopt_variant(
        &self,
        task_id: &str,
        from_path: &Path,
        from_branch: &str,
        base_sha: &str,
    ) -> Result<EnsuredWorktree, CaptainError> {
        let lock = lock_for(&self.ensuring, task_id);
        let _held = lock.lock().await;
        if !is_trial_branch(from_branch) {
            return Err(validation(format!("{from_branch} is not a trial branch")));
        }
        self.require_owned(from_path)?;
        let rec = self.record_of(task_id)?;
        let repo = match &rec {
            Some(r) => r.repo.clone(),
            None => self.repo_for(Some(task_id)).await?,
        };
        let repo_p = Path::new(&repo);
        let path = self.path_for(task_id);
        let branch = self.branch_for(task_id, repo_p).await?;
        let from_exists = self.branch_exists(repo_p, from_branch).await;
        // Git went further before than what is recorded (a daemon killed in the middle of a pick,
        // exploratory P29): go on from there. The place was empty of work when that pick began.
        if self.is_half_adopted(task_id, from_branch).await? {
            if from_exists {
                self.g(repo_p, &["branch", "-m", from_branch, &branch])
                    .await?;
            }
            self.on_renamed(task_id, repo_p, Path::new(&path), from_branch, &branch)
                .await?;
            return self.record_adopted(task_id, &repo, &path, &branch, base_sha);
        }
        if !from_exists {
            return Err(cleaned_up(from_branch));
        }
        // The task's own place must be empty of work: nothing committed past the trial's base and
        // nothing uncommitted.
        let own_live = rec
            .as_ref()
            .is_some_and(|r| r.removed_at.is_none() && r.path == path)
            && !self.unfinished(Path::new(&path))
            && self.is_worktree(Path::new(&path)).await;
        if own_live {
            let dirty = self.dirty_files(Path::new(&path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s own worktree has uncommitted changes ({}); a pick would replace it",
                        dirty.len()
                    ),
                )
                .with_data(json!({ "dirtyFiles": dirty })));
            }
        }
        if self.branch_exists(repo_p, &branch).await {
            let ahead = self
                .g(
                    repo_p,
                    &[
                        "rev-list",
                        "--count",
                        &format!("{base_sha}..refs/heads/{branch}"),
                    ],
                )
                .await?;
            if ahead != "0" {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "{branch} has {ahead} commit(s) of its own beyond the trial's base; a pick would replace them"
                    ),
                )
                .with_hint("pick again after moving that work elsewhere, or delete the branch"));
            }
        }
        if own_live {
            self.g(repo_p, &["worktree", "remove", &path]).await?;
            self.removed(Path::new(&path)).await;
        }
        if self.branch_exists(repo_p, &branch).await {
            self.g(repo_p, &["branch", "-D", &branch]).await?;
        }
        self.make_room(repo_p, Path::new(&path)).await?;
        if self.is_worktree(from_path).await {
            let from = from_path.to_string_lossy();
            self.g(repo_p, &["worktree", "move", &from, &path]).await?;
            self.removed(from_path).await;
        } else {
            self.add_worktree(repo_p, Path::new(&path), &[&path, from_branch])
                .await?;
        }
        // Renaming a branch checked out in a worktree moves that worktree's HEAD with it.
        self.g(repo_p, &["branch", "-m", from_branch, &branch])
            .await?;
        // A moved worktree keeps its first admin name; one re-made here gets the path's own. Either
        // way it must be this directory's, or later pinned calls would use another's.
        let moved_as = from_path.file_name().unwrap_or_default();
        if check_registered(Path::new(&path), repo_p).is_err()
            && let Err(e) = check_registered_as(Path::new(&path), repo_p, moved_as)
        {
            return Err(CaptainError::new(ErrorCode::Conflict, e));
        }
        tracing::info!(task_id, from_branch, path, "trial variant adopted");
        self.record_adopted(task_id, &repo, &path, &branch, base_sha)
    }

    /// Git renames the branch first and the worktree's HEAD after it. Cut in between, or with a lock
    /// a killed git left, HEAD names a branch that is gone, and what the next agent commits there
    /// starts a history of its own.
    async fn on_renamed(
        &self,
        task_id: &str,
        repo: &Path,
        path: &Path,
        from: &str,
        to: &str,
    ) -> Result<(), CaptainError> {
        if self.branch_at(repo, path).await.as_deref() != Some(from) {
            return Ok(());
        }
        // Pinned here: nothing is recorded for the directory yet.
        let moved = self.moved_variant_name(task_id, repo, path);
        let pin = match &moved {
            Some(name) => pin_worktree_as(repo, path, name),
            None => pin_worktree(repo, path),
        };
        let options = GitOptions {
            pin: Some(pin.unwrap_or_else(GitPin::Refused)),
            ..self.git_options(repo)
        };
        let to = format!("refs/heads/{to}");
        git_ok(path, &["symbolic-ref", "HEAD", &to], &options).await?;
        Ok(())
    }

    pub(super) fn record_adopted(
        &self,
        task_id: &str,
        repo: &str,
        path: &str,
        branch: &str,
        base_sha: &str,
    ) -> Result<EnsuredWorktree, CaptainError> {
        let p = RecordWorktreeParams {
            task_id: task_id.to_owned(),
            repo: repo.to_owned(),
            path: path.to_owned(),
            branch: branch.to_owned(),
            base_sha: base_sha.to_owned(),
        };
        let rec = self
            .store()
            .command_as("system", |c, ctx| c.worktree_record(ctx, &p))?
            .worktree;
        self.made(Path::new(path))?;
        Ok(EnsuredWorktree {
            path: rec.path,
            branch: rec.branch,
            base_sha: rec.base_sha,
            created: true,
        })
    }

    /// Re-pick (§21.3: the person may change a pick): the task's current work goes back to the
    /// variant branch it came from, so nothing is lost and the other variant can be adopted. The
    /// task's worktree must be clean; its directory is removed, the branch is kept.
    pub async fn release_to_variant(
        &self,
        task_id: &str,
        to_branch: &str,
    ) -> Result<(), CaptainError> {
        let lock = lock_for(&self.ensuring, task_id);
        let _held = lock.lock().await;
        if !is_trial_branch(to_branch) {
            return Err(validation(format!("{to_branch} is not a trial branch")));
        }
        let Some(rec) = self.record_of(task_id)? else {
            return Ok(());
        };
        let repo_p = Path::new(&rec.repo);
        let live = rec.removed_at.is_none() && self.is_worktree(Path::new(&rec.path)).await;
        if live {
            let dirty = self.dirty_files(Path::new(&rec.path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s worktree has uncommitted changes ({}); commit them before picking again",
                        dirty.len()
                    ),
                )
                .with_data(json!({ "dirtyFiles": dirty })));
            }
        }
        let own = self.branch_exists(repo_p, &rec.branch).await;
        // Without the task's branch, it already went back before a cut re-pick.
        if own && self.branch_exists(repo_p, to_branch).await {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("{to_branch} exists already; the earlier pick can't go back to it"),
            ));
        }
        if own {
            self.g(repo_p, &["branch", "-m", &rec.branch, to_branch])
                .await?;
        }
        if live {
            self.g(repo_p, &["worktree", "remove", &rec.path]).await?;
            self.removed(Path::new(&rec.path)).await;
        }
        self.store()
            .command_as("system", |c, ctx| c.worktree_removed(ctx, task_id))?;
        Ok(())
    }

    /// Where every variant of a trial on `task_id` starts: where the task itself started, so each
    /// variant does the whole task (§21.2). A task worktree with no commits of its own starts them
    /// at its HEAD (it may have taken in its parent's work since); one that holds the task's own
    /// commits, or a task whose work already merged, starts them at its recorded base: from HEAD
    /// they would find the task done, change nothing and pass. A task worktree with uncommitted
    /// files is refused: the variants would silently start without them.
    pub async fn trial_base(&self, task_id: &str) -> Result<(String, String), CaptainError> {
        if self.is_plain(task_id)? {
            return Err(validation(format!(
                "task {task_id}'s tree works in no repository: a trial compares git branches"
            )));
        }
        if let Some(rec) = self.live_record(task_id).await? {
            let dirty = self.dirty_files(Path::new(&rec.path)).await?;
            if !dirty.is_empty() {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!(
                        "task {task_id}'s worktree has uncommitted files ({}): commit or discard them first",
                        dirty.join(", ")
                    ),
                ));
            }
            let cwd = Path::new(&rec.path);
            let head = self.g(cwd, &["rev-parse", "HEAD"]).await?;
            let range = format!("{}..HEAD", rec.base_sha);
            let own = self
                .g(cwd, &["rev-list", "--count", "--no-merges", &range])
                .await?;
            if own.trim() != "0" || rec.merged_sha.is_some() {
                return Ok((rec.repo, rec.base_sha));
            }
            return Ok((rec.repo, head.trim().to_owned()));
        }
        if let Some(rec) = self.record_of(task_id)?.filter(|r| r.merged_sha.is_some()) {
            // Merged and cleaned up: the parent's branch now holds the task's work.
            return Ok((rec.repo, rec.base_sha));
        }
        let repo = self.repo_for(Some(task_id)).await?;
        let sha = self.cut_point(&repo, task_id).await?;
        Ok((repo, sha))
    }

    /// A variant's worktree on a new branch at `sha`. Not recorded as the task's worktree: only
    /// the picked variant becomes that. It stays unfinished until the caller says [`Self::made`]:
    /// installing takes minutes, and a daemon that ended meanwhile left directories and branches
    /// that stood in the way of every later trial on the task.
    pub async fn add_trial_worktree(
        &self,
        task_id: &str,
        repo: &str,
        path: &str,
        branch: &str,
        sha: &str,
    ) -> Result<(), CaptainError> {
        let repo_p = Path::new(repo);
        self.clear_variant(repo_p, Path::new(path), branch).await?;
        self.make_room(repo_p, Path::new(path)).await?;
        if self.branch_exists(repo_p, branch).await {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!("branch {branch} already exists (an earlier trial's variant)"),
            )
            .with_hint("pick or clean up the earlier trial first"));
        }
        self.add_worktree(repo_p, Path::new(path), &["-b", branch, path, sha])
            .await?;
        // As for a task's worktree: the admin directory must be this one's, not one an agent made
        // ahead of it.
        if let Err(e) = check_registered(Path::new(path), repo_p) {
            let _ = self
                .raw(repo_p, &["worktree", "remove", "--force", path])
                .await;
            let _ = self.raw(repo_p, &["branch", "-D", branch]).await;
            self.made(Path::new(path))?;
            return Err(CaptainError::new(ErrorCode::Conflict, e));
        }
        // Like a task's worktree (#346): hooks and dependencies, so a variant does not install
        // them itself from inside its sandbox (dogfood r4: pnpm then put a 160 MB `.pnpm-store`
        // in the worktree, and the trial counted its 8k files as the variant's changes).
        self.prepare(task_id, Path::new(path), repo_p, sha).await;
        Ok(())
    }

    /// An error when git cannot compare `dir` with `base`. [`Self::diff_size`] then counts no file,
    /// which reads as "the variant changed nothing" of one whose repository was moved away.
    pub async fn comparable(&self, dir: &Path, base: &str) -> Result<(), CaptainError> {
        if !dir.exists() {
            return Err(validation(format!("{} is gone", dir.display())));
        }
        let commit = format!("{base}^{{commit}}");
        let r = self.raw(dir, &["rev-parse", "--verify", &commit]).await;
        if r.code == 0 {
            return Ok(());
        }
        let why = r.stderr.trim();
        Err(validation(format!(
            "git could not read {}: {why}",
            dir.display()
        )))
    }

    /// Files changed, lines added and removed in `dir` since `base`, uncommitted work and new
    /// files included (what a verifier sees with `git diff <base>`).
    pub async fn diff_size(&self, dir: &Path, base: &str) -> (i64, i64, i64) {
        let mut files = 0;
        let mut ins = 0;
        let mut del = 0;
        let numstat = self.raw(dir, &["diff", "--numstat", base]).await;
        for line in numstat.stdout.lines() {
            let mut parts = line.split('\t');
            let (Some(a), Some(d), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            // A cache an agent committed is not its work (a variant read as "8 files +0 −0").
            if super::is_build_junk(path) {
                continue;
            }
            files += 1;
            // Binary files show `-`.
            ins += a.parse::<i64>().unwrap_or(0);
            del += d.parse::<i64>().unwrap_or(0);
        }
        let untracked = self
            .raw(dir, &["ls-files", "--others", "--exclude-standard"])
            .await;
        for f in untracked
            .stdout
            .lines()
            .filter(|l| !l.is_empty() && !super::is_build_junk(l))
        {
            files += 1;
            if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
                ins += i64::try_from(text.lines().count()).unwrap_or(0);
            }
        }
        (files, ins, del)
    }

    /// Commits what a finished variant left uncommitted (new files too, ignored ones and caches
    /// not) onto its branch, so comparing two variants' branches sees all of their work (12/21:
    /// two variants that differed only in untracked files compared as identical). Plumbing, not
    /// `git commit`: the person's hooks must not run on a variant. `true` when it committed.
    pub async fn commit_leftovers(&self, dir: &Path) -> Result<bool, CaptainError> {
        self.g(dir, &["add", "-A"]).await?;
        let junk = self
            .g(dir, &["diff", "--cached", "--name-only"])
            .await?
            .lines()
            .filter(|l| super::is_build_junk(l))
            .map(str::to_owned)
            .collect::<Vec<_>>();
        for chunk in junk.chunks(100) {
            let mut args = vec!["reset", "-q", "--"];
            args.extend(chunk.iter().map(String::as_str));
            self.g(dir, &args).await?;
        }
        let tree = self.g(dir, &["write-tree"]).await?;
        let head_tree = self.g(dir, &["rev-parse", "HEAD^{tree}"]).await?;
        if tree.trim() == head_tree.trim() {
            return Ok(false);
        }
        let msg = "Uncommitted work at the end of the eval run (committed by Quoll)";
        let args = ["commit-tree", tree.trim(), "-p", "HEAD", "-m", msg];
        let sha = if let Ok(s) = self.g(dir, &args).await {
            s
        } else {
            // No identity configured for the person: the commit still needs one.
            let mut named = vec![
                "-c",
                "user.name=Quoll",
                "-c",
                "user.email=captain@localhost",
            ];
            named.extend(args);
            self.g(dir, &named).await?
        };
        self.g(dir, &["update-ref", "HEAD", sha.trim()]).await?;
        Ok(true)
    }
}
