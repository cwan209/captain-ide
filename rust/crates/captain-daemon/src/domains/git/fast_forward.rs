//! Moves the person's own checkout forward, and puts it right when that does not finish
//! (exploratory G16 and D9, 12/22). Git writes the files first, then the index, then the branch, so
//! a git that is stopped, or fails, in between leaves a checkout that is neither the old commit nor
//! the new one, and the next card blamed the person for "uncommitted changes".
//!
//! The files are swapped in by [`Swap`], so that nothing saved meanwhile is replaced (G36); git
//! writes them itself only where that cannot be done.
//!
//! What was about to happen is on disk while it happens, so the next daemon can put it right too.
//! Only what git wrote is undone: a file is touched when it holds the new commit's version (or the
//! beginning of it), and never when the person has changed it since. Git's lock is never removed
//! here: git drops its own when it is asked to end, and one that is still there could be the
//! person's.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::cmd::{GitOptions, GitPin, git, git_ok, git_ok_untrimmed};
use super::leftover;
use super::swap::{Swap, prune, through_a_link};
use super::worktrees::Worktrees;
use crate::domains::proc::Output;

/// A fast-forward under way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Moving {
    repo: PathBuf,
    prev: String,
    sha: String,
    /// Files the new commit adds that were there before, so not git's.
    there: Vec<String>,
    /// The files are not git's work but [`Swap`]'s, whose own note is in this directory.
    #[serde(default)]
    stage: Option<PathBuf>,
}

/// Why a checkout is still not as it was.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Left {
    /// Git's lock file: left by a git that was killed, or a git of the person's at work.
    Lock(PathBuf),
    /// It could not be done now; worth trying again.
    NotYet(String),
    /// Files that are neither version. All others are as before, and nothing is tried again.
    Changed(Vec<String>),
}

fn why(e: impl std::fmt::Display) -> Left {
    Left::NotYet(e.to_string().trim().trim_end_matches('.').to_owned())
}

impl Worktrees {
    fn moving_file(&self, repo: &Path) -> PathBuf {
        let mut name = String::new();
        for b in Sha256::digest(repo.to_string_lossy().as_bytes())
            .iter()
            .take(8)
        {
            let _ = write!(name, "{b:02x}");
        }
        self.in_progress_dir().join(format!("landing-{name}.json"))
    }

    /// Repositories whose checkout an unfinished fast-forward may have left half updated.
    pub(super) fn cut_off(&self) -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(self.in_progress_dir()) else {
            return Vec::new();
        };
        rd.filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| read(&p))
            .map(|m| m.repo)
            .collect()
    }

    pub(super) fn is_cut_off(&self, repo: &Path) -> bool {
        self.moving_file(repo).exists()
    }

    /// `git merge --ff-only` of `base` to `sha` in the clean checkout of `repo`. Refused when the
    /// person has switched to another branch by now, which would get the work in its place. When git does not get there,
    /// what it had done is undone; `Err`: not (all) of it could be.
    ///
    /// One at a time per repository, as for [`Self::put_right`]: the caller holds its turn.
    pub(super) async fn fast_forward(
        &self,
        repo: &Path,
        base: &str,
        prev: &str,
        sha: &str,
    ) -> Result<Output, Left> {
        let opts = self.git_options(repo);
        let base = format!("refs/heads/{base}");
        let file = self.moving_file(repo);
        let added = changes(repo, prev, sha, &opts).await?;
        let there: Vec<String> = added
            .iter()
            .filter(|(f, s)| **s == 'A' && std::fs::symlink_metadata(repo.join(f)).is_ok())
            .map(|(f, _)| f.clone())
            .collect();
        let stage = file.with_extension("files");
        // With something in the way git refuses, and names it.
        let swaps = there.is_empty() && can_swap(repo, prev, sha, &stage, &opts).await;
        let moving = Moving {
            repo: repo.to_path_buf(),
            prev: prev.to_owned(),
            sha: sha.to_owned(),
            there,
            stage: swaps.then(|| stage.clone()),
        };
        // As late as can be: comparing the two takes a while in a large repository.
        if !is_on(repo, &base, &opts).await {
            clear(&stage);
            return Ok(stopped(SWITCHED));
        }
        write(&file, &moving).map_err(why)?;
        let with_pid = GitOptions {
            pid_file: Some(file.with_extension("pid")),
            ..opts.clone()
        };
        let out = if swaps {
            swap_in(repo, &base, &moving, &stage, added.into_iter(), &with_pid).await
        } else {
            let args = [
                "merge",
                "--ff-only",
                // Checked before this too; it holds for a file made since.
                "--no-overwrite-ignore",
                "--quiet",
                sha,
            ];
            Ok(with_pid.run(repo, &args).await)
        };
        if out.as_ref().is_ok_and(|o| o.code == 0) {
            if swaps {
                settle(repo, &stage, &opts).await;
            }
            forget(&file);
        } else {
            self.put_right(repo).await?;
        }
        out
    }

    /// Undoes what an unfinished fast-forward left in `repo`'s checkout; nothing to do when there
    /// was none.
    pub(super) async fn put_right(&self, repo: &Path) -> Result<(), Left> {
        let file = self.moving_file(repo);
        let Some(m) = read(&file) else {
            forget(&file);
            return Ok(());
        };
        if !repo.is_dir() {
            forget(&file);
            return Ok(());
        }
        leftover::end(&file.with_extension("pid"), &m.sha)
            .await
            .map_err(Left::NotYet)?;
        let opts = self.git_options(repo);
        if let Some(GitPin::At { git_dir, .. }) = &opts.pin {
            let lock = git_dir.join("index.lock");
            if lock.exists() {
                return Err(Left::Lock(lock));
            }
        }
        let head = Box::pin(git_ok(repo, &["rev-parse", "HEAD"], &opts))
            .await
            .map_err(why)?;
        // It got there after all, or the person has moved on since: nothing of ours is left to undo.
        if head != m.prev {
            if let Some(stage) = &m.stage {
                settle(repo, stage, &opts).await;
            }
            forget(&file);
            return Ok(());
        }
        let out = match &m.stage {
            Some(stage) => swap_back(repo, &m, stage, &opts).await,
            None => undo(repo, &m, &opts).await,
        };
        if matches!(out, Ok(()) | Err(Left::Changed(_))) {
            tracing::info!(repo = %repo.display(), prev = m.prev, sha = m.sha, ?out, "undid an unfinished fast-forward");
            forget(&file);
        }
        out
    }
}

fn read(file: &Path) -> Option<Moving> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// Written beside and renamed: half a note would be no note.
fn write(file: &Path, m: &Moving) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(file.with_extension("pid"));
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(m)?)?;
    std::fs::rename(tmp, file)
}

fn forget(file: &Path) {
    clear(&file.with_extension("files"));
    for f in [file.to_path_buf(), file.with_extension("pid")] {
        if let Err(e) = std::fs::remove_file(&f)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(file = %f.display(), error = %e, "could not remove a note");
        }
    }
}

fn clear(stage: &Path) {
    if let Err(e) = std::fs::remove_dir_all(stage)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %stage.display(), error = %e, "could not remove staged files");
    }
}

/// Whether [`Swap`] can bring `repo` from `prev` to `sha`. Not with a submodule among the changes,
/// nor with files the index hides from git (a sparse checkout, `--skip-worktree`,
/// `--assume-unchanged`): git has rules of its own for those.
async fn can_swap(repo: &Path, prev: &str, sha: &str, stage: &Path, opts: &GitOptions) -> bool {
    clear(stage);
    if !matches!(opts.pin, Some(GitPin::At { .. }))
        || std::fs::create_dir_all(Swap::new_files(stage)).is_err()
        || !Swap::possible(repo, stage)
    {
        return false;
    }
    // Not a fast-forward: git refuses, and says so.
    let ahead = ["merge-base", "--is-ancestor", prev, sha];
    if opts.run(repo, &ahead).await.code != 0 {
        return false;
    }
    let raw = ["diff", "--raw", "--no-renames", "-z", prev, sha];
    let raw = opts.run(repo, &raw).await;
    let submodule = |r: &str| r.starts_with(':') && r.split([':', ' ']).any(|m| m == "160000");
    if raw.code != 0 || raw.stdout.split('\0').any(submodule) {
        return false;
    }
    let flags = opts.run(repo, &["ls-files", "-v", "-z"]).await;
    flags.code == 0
        && !flags
            .stdout
            .split('\0')
            .any(|f| f.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase()))
}

/// The fast-forward with [`Swap`]: the files, then the index, then the branch, as git does it.
async fn swap_in(
    repo: &Path,
    base: &str,
    m: &Moving,
    stage: &Path,
    files: impl Iterator<Item = (String, char)>,
    opts: &GitOptions,
) -> Result<Output, Left> {
    let mut swap = Swap::look(repo, stage, files);
    // As before a landing, staged changes included.
    let clean = ["status", "--porcelain", "--untracked-files=no"];
    let slow = GitOptions {
        timeout: Some(COMPARE_TIMEOUT),
        ..opts.clone()
    };
    let clean = slow.run(repo, &clean).await;
    if clean.code != 0 {
        return Ok(clean);
    }
    let changed = "files were changed while Captain was merging";
    if !clean.stdout.is_empty() {
        return Ok(stopped(changed));
    }
    // Only the slow part, and nowhere near the checkout: git's own rules for filters, line ends
    // and modes, in a work tree that has none of the files yet.
    let aside = GitOptions {
        pin: opts.pin.clone().map(|p| match p {
            GitPin::At {
                git_dir,
                common_dir,
                ..
            } => GitPin::At {
                git_dir,
                work_tree: Some(Swap::new_files(stage)),
                common_dir,
            },
            refused @ GitPin::Refused(_) => refused,
        }),
        index: Some(stage.join("index")),
        ..opts.clone()
    };
    let steps: [&[&str]; 2] = [
        &["read-tree", &m.prev],
        &["read-tree", "-m", "-u", &m.prev, &m.sha],
    ];
    for args in steps {
        let out = aside.run(&Swap::new_files(stage), args).await;
        if out.code != 0 {
            return Ok(out);
        }
    }
    if !swap.staged() {
        return Ok(stopped(changed));
    }
    swap.save().map_err(why)?;
    if let Some(f) = swap.put_in().await.map_err(why)? {
        let why = format!("{f} was changed while Captain was merging");
        return Ok(stopped(&why));
    }
    let index = ["read-tree", "-i", "-m", &m.prev, &m.sha];
    let out = opts.run(repo, &index).await;
    if out.code != 0 {
        return Ok(out);
    }
    // Not `git merge`: it can write files once more, and has nothing left to do but this.
    if !is_on(repo, base, opts).await {
        return Ok(stopped(SWITCHED));
    }
    let args = [
        "update-ref",
        "-m",
        "merge: Fast-forward",
        base,
        &m.sha,
        &m.prev,
    ];
    Ok(opts.run(repo, &args).await)
}

/// The swap is over. Git must know the files in the checkout for unchanged, or commands that do not
/// look for themselves fail (`reset --keep`, which the landing's note gives for undoing it: "not
/// uptodate"). Only after the stage is gone: a file's change time moves when its other link goes.
async fn settle(repo: &Path, stage: &Path, opts: &GitOptions) {
    clear(stage);
    let slow = GitOptions {
        timeout: Some(COMPARE_TIMEOUT),
        ..opts.clone()
    };
    let args = ["update-index", "-q", "--refresh"];
    let _ = slow.run(repo, &args).await;
}

const SWITCHED: &str = "the branch was switched while Captain was merging";

/// Whether `repo`'s checkout is on the branch `full`.
async fn is_on(repo: &Path, full: &str, opts: &GitOptions) -> bool {
    let on = opts.run(repo, &["symbolic-ref", "--quiet", "HEAD"]).await;
    on.code == 0 && on.stdout.trim() == full
}

fn stopped(why: &str) -> Output {
    Output {
        code: 1,
        stdout: String::new(),
        stderr: why.to_owned(),
        timed_out: false,
        left_running: false,
    }
}

/// Undoes [`swap_in`].
async fn swap_back(repo: &Path, m: &Moving, stage: &Path, opts: &GitOptions) -> Result<(), Left> {
    // Without its note no file was moved yet.
    let Some(swap) = Swap::saved(stage) else {
        return Ok(());
    };
    let theirs = swap.take_back().await.map_err(why)?;
    let staged = ["diff", "--cached", "--quiet", &m.prev];
    if opts.run(repo, &staged).await.code != 0 {
        // Refused when the index is the old commit's but for what the person staged: then it stays.
        let back = ["read-tree", "-i", "-m", &m.sha, &m.prev];
        let out = opts.run(repo, &back).await;
        tracing::info!(code = out.code, stderr = out.stderr, "index put back");
    }
    settle(repo, stage, opts).await;
    if theirs.is_empty() {
        Ok(())
    } else {
        Err(Left::Changed(theirs))
    }
}

impl GitOptions {
    async fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        Box::pin(git(cwd, args, self)).await
    }
}

/// The files that differ between two commits, and how: `A`, `D`, `M` or `T`.
async fn changes(
    repo: &Path,
    from: &str,
    to: &str,
    opts: &GitOptions,
) -> Result<BTreeMap<String, char>, Left> {
    let args = ["diff", "--no-renames", "--name-status", "-z", from, to];
    let out = Box::pin(git_ok_untrimmed(repo, &args, opts))
        .await
        .map_err(why)?;
    let mut it = out.split('\0');
    let mut all = BTreeMap::new();
    while let (Some(s), Some(f)) = (it.next().and_then(|s| s.chars().next()), it.next()) {
        all.insert(f.to_owned(), s);
    }
    Ok(all)
}

/// Comparing runs the person's filters over every file the work changes (Git LFS hashes them).
const COMPARE_TIMEOUT: Duration = Duration::from_secs(600);

/// Those of `files` whose content on disk is not what the index of `opts` has.
async fn differing(
    repo: &Path,
    files: &[String],
    opts: &GitOptions,
) -> Result<HashSet<String>, Left> {
    let opts = &GitOptions {
        timeout: Some(COMPARE_TIMEOUT),
        ..opts.clone()
    };
    let mut found = HashSet::new();
    for chunk in files.chunks(200) {
        let mut args = vec![
            // Off, a file that was only written again counts as different.
            "-c",
            "diff.autoRefreshIndex=true",
            "--literal-pathspecs",
            "diff",
            "--no-ext-diff",
            "--no-renames",
            "--name-only",
            "-z",
            "--",
        ];
        args.extend(chunk.iter().map(String::as_str));
        let out = Box::pin(git_ok_untrimmed(repo, &args, opts))
            .await
            .map_err(why)?;
        found.extend(out.split('\0').filter(|f| !f.is_empty()).map(str::to_owned));
    }
    Ok(found)
}

/// Undoes what a git that was bringing the checkout from `prev` to `sha` wrote before it failed.
pub(super) async fn put_back(
    repo: &Path,
    prev: &str,
    sha: &str,
    opts: &GitOptions,
) -> Result<(), Left> {
    let m = Moving {
        repo: repo.to_path_buf(),
        prev: prev.to_owned(),
        sha: sha.to_owned(),
        there: Vec::new(),
        stage: None,
    };
    undo(repo, &m, opts).await
}

async fn undo(repo: &Path, m: &Moving, opts: &GitOptions) -> Result<(), Left> {
    // All files and the index were written, and only the branch did not move (D9): git itself can
    // go back, and refuses if anything was changed since.
    let staged = ["diff", "--cached", "--quiet"];
    let is_at = async |commit: &str| {
        let mut args = staged.to_vec();
        args.push(commit);
        Box::pin(git(repo, &args, opts)).await.code == 0
    };
    if !is_at(&m.prev).await && is_at(&m.sha).await {
        let back = ["read-tree", "-m", "-u", &m.sha, &m.prev];
        return Box::pin(git_ok(repo, &back, opts))
            .await
            .map(|_| ())
            .map_err(why);
    }
    // Else the index is still the old commit's, apart from what the person staged since.
    let cached = [
        "diff",
        "--cached",
        "--no-renames",
        "--name-only",
        "-z",
        &m.prev,
    ];
    let cached = Box::pin(git_ok_untrimmed(repo, &cached, opts))
        .await
        .map_err(why)?;
    let cached: HashSet<&str> = cached.split('\0').collect();
    let all: BTreeMap<String, char> = changes(repo, &m.prev, &m.sha, opts)
        .await?
        .into_iter()
        .filter(|(f, _)| !cached.contains(f.as_str()) && !m.there.contains(f))
        .filter(|(f, _)| !through_a_link(repo, f))
        .collect();

    let old: Vec<String> = all
        .iter()
        .filter(|(_, s)| **s != 'A')
        .map(|(f, _)| f.clone())
        .collect();
    let changed = differing(repo, &old, opts).await?;
    let on_disk = |f: &str| std::fs::symlink_metadata(repo.join(f)).is_ok();
    // Files that are no longer the old commit's, by whoever.
    let touched: Vec<String> = all
        .iter()
        .filter(|(f, s)| {
            if **s == 'A' {
                on_disk(f)
            } else {
                changed.contains(*f)
            }
        })
        .map(|(f, _)| f.clone())
        .collect();
    if touched.is_empty() {
        return Ok(());
    }

    let tmp = tempfile::tempdir().map_err(why)?;
    let new = GitOptions {
        index: Some(tmp.path().join("index")),
        ..opts.clone()
    };
    Box::pin(git_ok(repo, &["read-tree", &m.sha], &new))
        .await
        .map_err(why)?;
    let there: Vec<String> = touched
        .iter()
        .filter(|f| all[*f] != 'D' && on_disk(f))
        .cloned()
        .collect();
    let not_new = differing(repo, &there, &new).await?;
    let mut theirs = Vec::new();
    let (mut remove, mut restore) = (Vec::new(), Vec::new());
    for f in touched {
        // Gone is what the new commit wants of a file it deletes, and what a git that was replacing
        // one leaves for a moment. The content is in the old commit either way.
        let ours = !on_disk(&f)
            || (all[&f] != 'D'
                && (!not_new.contains(&f) || begun(repo, &f, tmp.path(), &new).await));
        if !ours {
            theirs.push(f);
        } else if all[&f] == 'A' {
            remove.push(f);
        } else {
            restore.push(f);
        }
    }
    // Before the rest: a new directory can sit where an old file was.
    for f in &remove {
        take_away(repo, f).map_err(|e| why(format!("{f}: {e}")))?;
    }
    for chunk in restore.chunks(200) {
        let mut args = vec!["checkout-index", "--force", "--"];
        args.extend(chunk.iter().map(String::as_str));
        Box::pin(git_ok(repo, &args, opts)).await.map_err(why)?;
    }
    if let Some(f) = differing(repo, &restore, opts).await?.into_iter().next() {
        return Err(why(format!("{f} is still not as it was")));
    }
    if theirs.is_empty() {
        Ok(())
    } else {
        Err(Left::Changed(theirs))
    }
}

/// The file is the first part of the new version: git was writing it. Nothing in it is lost.
async fn begun(repo: &Path, f: &str, tmp: &Path, new: &GitOptions) -> bool {
    let Ok(have) = std::fs::read(repo.join(f)) else {
        return false;
    };
    if have.is_empty() {
        return true;
    }
    let prefix = format!("--prefix={}/new/", tmp.display());
    let args = ["checkout-index", "--force", &prefix, "--", f];
    Box::pin(git(repo, &args, new)).await.code == 0
        && std::fs::read(tmp.join("new").join(f)).is_ok_and(|full| full.starts_with(&have))
}

/// Removes a file and the directories that are empty without it, as git does.
fn take_away(repo: &Path, f: &str) -> std::io::Result<()> {
    let path = repo.join(f);
    if std::fs::symlink_metadata(&path)?.is_dir() {
        std::fs::remove_dir(&path)?; // A submodule's place.
    } else {
        std::fs::remove_file(&path)?;
    }
    prune(repo, &path);
    Ok(())
}

#[cfg(test)]
#[path = "fast_forward_tests.rs"]
mod tests;
