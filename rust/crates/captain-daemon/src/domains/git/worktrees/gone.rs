//! What a running task loses under its agent: its directory, or its branch (exploratory MR5 and
//! MR6, 12/23). Somebody cleans up a disk, or prunes branches, and the agent works on.

use std::io::Write as _;
use std::path::Path;

use captain_core::WorktreeRecord;
use captain_protocol::CaptainError;

use super::cleanup::remove_all;
use super::making::{admin_dir, is_for};
use super::{Worktrees, internal};

/// Deeper than anything an agent leaves in a directory that is gone.
const MAX_DEPTH: usize = 6;

/// Whether nothing under `dir` holds anything: directories and empty files only. Claude Code makes
/// `.claude/…` again in a worktree that was deleted while it ran.
fn hollow(dir: &Path, depth: usize) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.into_iter().all(|e| {
        let Ok(e) = e else { return false };
        match e.metadata() {
            Ok(m) if m.is_dir() => depth > 0 && hollow(&e.path(), depth - 1),
            Ok(m) => m.is_file() && m.len() == 0,
            Err(_) => false,
        }
    })
}

/// Removes `dir` when it holds nothing at all.
pub(super) fn remove_hollow(dir: &Path) -> Result<bool, CaptainError> {
    if !hollow(dir, MAX_DEPTH) {
        return Ok(false);
    }
    remove_all(dir)?;
    Ok(true)
}

/// Whether the worktree at `path` is still there. One that lost only its `.git` file gets it
/// back: without it an agent finds no repository, or the one around it.
pub(super) fn still_there(repo: &Path, path: &Path) -> Result<bool, CaptainError> {
    let link = path.join(".git");
    if std::fs::symlink_metadata(&link).is_ok() {
        return Ok(true);
    }
    if !path.is_dir() || hollow(path, MAX_DEPTH) {
        return Ok(false);
    }
    let Some(admin) = admin_dir(repo, path).filter(|a| is_for(a, path)) else {
        return Ok(false);
    };
    let new = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&link);
    new.and_then(|mut f| writeln!(f, "gitdir: {}", admin.display()))
        .map_err(|e| internal(format!("{}: {e}", link.display())))?;
    tracing::info!(path = %path.display(), "a worktree without its .git file got it back");
    Ok(true)
}

impl Worktrees {
    /// A branch deleted under its agent: the next commit there has no parent, and git merges it
    /// into nothing ("unrelated histories"). Ties it to where the task started, keeping its commits
    /// and every file as they are.
    pub(super) async fn tie_to_base(&self, rec: &WorktreeRecord) -> Result<(), CaptainError> {
        let (dir, repo) = (Path::new(&rec.path), Path::new(&rec.repo));
        let head = self
            .raw(dir, &["rev-parse", "--verify", "--quiet", "HEAD"])
            .await;
        let head = head.stdout.trim();
        // 1 = both are here and share nothing; an unknown commit is another code.
        if head.is_empty()
            || self
                .raw(repo, &["merge-base", &rec.base_sha, head])
                .await
                .code
                != 1
            || self.shallow(repo).await
        {
            return Ok(());
        }
        let tree = format!("{head}^{{tree}}");
        let mut args = self.ident(dir).await;
        args.extend(
            [
                "commit-tree",
                &tree,
                "-p",
                &rec.base_sha,
                "-p",
                head,
                "-m",
                "Tie the work to the commit it started from",
            ]
            .map(str::to_owned),
        );
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let tied = self.g(dir, &args).await?;
        self.g(dir, &["update-ref", "HEAD", &tied, head]).await?;
        self.log_note(
            &rec.task_id,
            format!(
                "{} was deleted while its agent worked, so the new commits had no history. Captain tied them to the commit the task started from. Every file is there, but commits made before the branch was deleted may be missing from its history.",
                rec.branch
            ),
        )
    }

    /// In a shallow clone a missing common ancestor only means that it was not fetched.
    async fn shallow(&self, repo: &Path) -> bool {
        let r = self
            .raw(repo, &["rev-parse", "--is-shallow-repository"])
            .await;
        r.stdout.trim() != "false"
    }
}

#[cfg(test)]
#[path = "gone_tests.rs"]
mod tests;
