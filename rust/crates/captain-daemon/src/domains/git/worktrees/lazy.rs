//! Repositories that do not hold all their files (exploratory round 3, 12/23): a partial clone and
//! Git LFS both get a file's content from origin when git first writes it out. A new task starts
//! from what was merged on origin, which nobody has checked out here yet, so making its worktree
//! downloads, and that needs the person's login as a fetch does.

use std::path::Path;

/// Any git command here may have to download. `common_dir`: the repository's own git directory.
pub(super) fn downloads_as_needed(common_dir: &Path) -> bool {
    if common_dir.join("lfs").is_dir() {
        return true;
    }
    // Written by `git clone --filter`, for the remote it left files on.
    std::fs::read_to_string(common_dir.join("config")).is_ok_and(|c| c.lines().any(is_promisor))
}

fn is_promisor(line: &str) -> bool {
    line.split_once('=').is_some_and(|(k, v)| {
        k.trim().eq_ignore_ascii_case("promisor") && v.trim().eq_ignore_ascii_case("true")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{init_repo, sh_git};

    #[test]
    fn partial_clones_and_lfs_download_and_others_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join("full");
        init_repo(&full);
        assert!(!downloads_as_needed(&full.join(".git")));
        let url = format!("file://{}", full.display());
        sh_git(
            dir.path(),
            &["clone", "-q", "--filter=blob:none", &url, "part"],
        );
        assert!(downloads_as_needed(&dir.path().join("part/.git")));
        std::fs::create_dir(full.join(".git/lfs")).unwrap();
        assert!(downloads_as_needed(&full.join(".git")));
    }
}
