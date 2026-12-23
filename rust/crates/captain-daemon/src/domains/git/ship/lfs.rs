//! Git LFS files of a branch Captain pushes. Git LFS uploads them from a pre-push hook, and
//! Captain's git runs no hooks: the branch went out with only the pointers, which GitHub refuses, or
//! which nobody else can open (exploratory round 3, 12/23). So they are uploaded here, as the hook
//! does, before the branch that names them.

use std::path::Path;

use super::ShipTrees;
use crate::domains::git::cmd::{GitOptions, GitPin, git};

/// A first upload of large files takes far longer than a push of commits.
const UPLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1800);

impl ShipTrees {
    pub(super) async fn upload_lfs(&self, repo: &Path, branch: &str) -> Result<(), String> {
        let opts = GitOptions {
            network: true,
            timeout: Some(UPLOAD_TIMEOUT),
            ..self.worktrees.git_options(repo)
        };
        // Made by the first LFS file here; without it nothing of this repository is in LFS.
        let used = matches!(&opts.pin, Some(GitPin::At { common_dir, .. })
            if common_dir.join("lfs/objects").is_dir());
        if !used {
            return Ok(());
        }
        let remote = self.worktrees.remote_name(repo).await;
        let sent = Box::pin(git(repo, &["lfs", "push", &remote, branch], &opts)).await;
        if sent.code == 0 {
            return Ok(());
        }
        Err(format!(
            "Could not push {branch} to origin: its Git LFS files could not be uploaded: {}",
            sent.stderr.trim()
        ))
    }
}

/// The hook `git lfs install` writes: what it does is done above.
pub(super) fn is_lfs_hook(text: &str) -> bool {
    let mut lines = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .peekable();
    lines.peek().is_some() && lines.all(|l| l.contains("git-lfs") || l.starts_with("git lfs "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_git_lfs_own_hook_counts() {
        let own = "#!/bin/sh\ncommand -v git-lfs >/dev/null 2>&1 || { printf >&2 \"\\n%s\\n\\n\" \"This repository is configured for Git LFS but 'git-lfs' was not found on your path.\"; exit 2; }\ngit lfs pre-push \"$@\"\n";
        assert!(is_lfs_hook(own));
        assert!(!is_lfs_hook(&format!("{own}npm test\n")));
        assert!(!is_lfs_hook("#!/bin/sh\n"));
    }
}
