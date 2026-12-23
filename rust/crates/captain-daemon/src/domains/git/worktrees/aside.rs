//! Files git replaces for good when it merges into a task's worktree: ignored ones (`.env`, a
//! data file) that the other branch has under version control. Git keeps them in no commit and
//! says nothing, and `--no-overwrite-ignore` works only for a fast-forward (exploratory G1,
//! 12/22). In the person's own checkout a landing stops for them (`land.rs`); here it would stop
//! the whole tree over what is often a test's output, so a copy is kept and the task's log says
//! where.

use std::io;
use std::path::Path;

use captain_protocol::CaptainError;

use tempfile::TempDir;

use super::{Worktrees, internal, mkdir_private};
use crate::domains::git::cmd::{GitOptions, git};

/// Copies of what a merge is about to replace. Dropped, they are gone.
#[derive(Debug)]
pub(super) struct Aside {
    dir: TempDir,
    files: Vec<String>,
}

impl Worktrees {
    /// Before `from` (a full ref or a commit) is merged into the worktree `cwd` of `task_id`.
    pub(super) async fn copy_aside(
        &self,
        task_id: &str,
        cwd: &Path,
        from: &str,
    ) -> Result<Option<Aside>, CaptainError> {
        let opts = self.git_options(cwd);
        let mut files = Vec::new();
        for f in untracked_added(cwd, &format!("HEAD...{from}"), &opts).await {
            // Git refuses to merge over one that is not ignored. `./` because this command takes no
            // `--literal-pathspecs`, and a name may begin with a colon.
            let path = format!("./{f}");
            let ignored = self.raw(cwd, &["check-ignore", "-q", "--", &path]).await;
            if ignored.code == 0 && !self.same(cwd, from, &f).await {
                files.push(f);
            }
        }
        if files.is_empty() {
            return Ok(None);
        }
        let dir = self.d.worktrees_dir.with_file_name("kept-files");
        let dir = dir.join(task_id);
        mkdir_private(&dir)?;
        let failed = |what: &str, e: io::Error| {
            internal(format!(
                "could not keep a copy of {what} before a merge: {e}"
            ))
        };
        let dir = tempfile::Builder::new()
            .prefix("merge-")
            .tempdir_in(&dir)
            .map_err(|e| failed("replaced files", e))?;
        for f in &files {
            copy(&cwd.join(f), &dir.path().join(f)).map_err(|e| failed(f, e))?;
        }
        Ok(Some(Aside { dir, files }))
    }

    /// The merge went through: the copies stay, and the task's log says where.
    pub(super) fn keep_aside(
        &self,
        task_id: &str,
        from: &str,
        aside: Option<Aside>,
    ) -> Result<(), CaptainError> {
        let Some(Aside { dir, files }) = aside else {
            return Ok(());
        };
        self.log_note(
            task_id,
            format!(
                "Merging {from} replaced files in this worktree that were not in git: {}. The old ones are in {}",
                files.join(", "),
                dir.keep().display()
            ),
        )
    }

    async fn same(&self, cwd: &Path, from: &str, file: &str) -> bool {
        if !std::fs::symlink_metadata(cwd.join(file)).is_ok_and(|m| m.is_file()) {
            return false;
        }
        let here = ["hash-object", "--no-filters", "--", file];
        let here = self.raw(cwd, &here).await;
        let there = [
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{from}:{file}"),
        ];
        let there = self.raw(cwd, &there).await;
        here.code == 0 && there.code == 0 && here.stdout.trim() == there.stdout.trim()
    }
}

/// What lies in `cwd`, is not tracked there, and is in the way of a file `range` adds.
pub async fn untracked_added(cwd: &Path, range: &str, opts: &GitOptions) -> Vec<String> {
    let added = [
        "diff",
        "--no-renames",
        "--name-only",
        "--diff-filter=A",
        "-z",
        range,
    ];
    let added = Box::pin(git(cwd, &added, opts)).await;
    let mut found: Vec<String> = Vec::new();
    for f in added.stdout.split('\0').filter(|f| !f.is_empty()) {
        let Some(f) = lies_at(cwd, f) else {
            continue;
        };
        if found.iter().any(|x| x == f) {
            continue;
        }
        let tracked = ["--literal-pathspecs", "ls-files", "-z", "--", f];
        let tracked = Box::pin(git(cwd, &tracked, opts)).await;
        if tracked.code == 0 && tracked.stdout.is_empty() {
            found.push(f.to_owned());
        }
    }
    found
}

/// `file` when something is there, or the file that lies where one of its directories would go.
fn lies_at<'a>(cwd: &Path, file: &'a str) -> Option<&'a str> {
    let dirs = file.match_indices('/').map(|(at, _)| &file[..at]);
    for part in dirs {
        match std::fs::symlink_metadata(cwd.join(part)) {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Some(part),
            Err(_) => return None,
        }
    }
    // A link that points nowhere is a file here too.
    std::fs::symlink_metadata(cwd.join(file)).ok().map(|_| file)
}

pub(super) fn copy(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(up) = to.parent() {
        std::fs::create_dir_all(up)?;
    }
    let kind = std::fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
    }
    if kind.is_dir() {
        std::fs::create_dir_all(to)?;
        for e in std::fs::read_dir(from)? {
            let e = e?;
            copy(&e.path(), &to.join(e.file_name()))?;
        }
        return Ok(());
    }
    if !kind.is_file() {
        // A pipe or a socket holds nothing, and reading one would not end.
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ())
}

#[cfg(test)]
#[path = "aside_tests.rs"]
mod tests;
