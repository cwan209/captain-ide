//! Captain's own git runs no hooks: an agent could have written them, and they would run as the
//! person. So a repository's pre-push hook does not run on what Captain pushes. Real Claude, 12/23:
//! nobody was told, three times out of three (exploratory MR4).

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use super::ShipTrees;
use super::lfs::is_lfs_hook;
use crate::domains::git::cmd::git;

const HOOK: &str = "pre-push";

/// Said with the delivery. Empty in a repository without such a hook.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct SkippedHook(bool);

impl SkippedHook {
    /// After the PR's address in the task's history.
    pub fn in_history(&self) -> &'static str {
        if self.0 {
            " (the repository's pre-push hook did not run: Captain runs no hooks when it pushes)"
        } else {
            ""
        }
    }

    /// At the end of the PR's text.
    pub fn in_pr(&self) -> &'static str {
        if self.0 {
            "\n\n_Pushed by Captain, without the repository's `pre-push` hook._"
        } else {
            ""
        }
    }
}

/// Whether git would run a pre-push hook from `dir`.
fn has_hook(dir: &Path) -> bool {
    // husky puts a wrapper for every hook into `.husky/_`, which runs `.husky/<hook>` if there is
    // one.
    if dir.ends_with(".husky/_") {
        return dir.with_file_name(HOOK).is_file();
    }
    let file = dir.join(HOOK);
    std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        && !std::fs::read_to_string(&file).is_ok_and(|text| is_lfs_hook(&text))
}

impl ShipTrees {
    pub(super) async fn skipped_hook(&self, repo: &Path) -> SkippedHook {
        SkippedHook(self.hooks_dir(repo).await.is_some_and(|d| has_hook(&d)))
    }

    async fn hooks_dir(&self, repo: &Path) -> Option<PathBuf> {
        let opts = self.worktrees.git_options(repo);
        // Asked per scope: the `core.hooksPath` Captain passes to every git would answer otherwise.
        for scope in ["--local", "--global"] {
            let args = ["config", scope, "--type=path", "--get", "core.hooksPath"];
            let set = Box::pin(git(repo, &args, &opts)).await;
            if set.code == 0 && !set.stdout.trim().is_empty() {
                return Some(repo.join(set.stdout.trim()));
            }
        }
        let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let common = Box::pin(git(repo, &args, &opts)).await;
        (common.code == 0).then(|| Path::new(common.stdout.trim()).join("hooks"))
    }
}

#[cfg(test)]
mod tests {
    use super::super::landing::tests::Setup;
    use super::*;
    use crate::testkit::sh_git;

    fn write(path: &Path, mode: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[tokio::test]
    async fn only_a_hook_git_would_run_is_named() {
        let s = Setup::new();
        let says = async || !s.ship.skipped_hook(&s.ws).await.in_pr().is_empty();
        let own = s.ws.join(".git/hooks/pre-push");
        assert!(!says().await);
        write(&own, 0o644);
        assert!(!says().await, "not executable");
        write(&own, 0o755);
        assert!(says().await);

        sh_git(&s.ws, &["config", "core.hooksPath", ".husky/_"]);
        write(&s.ws.join(".husky/_/pre-push"), 0o755);
        assert!(!says().await, "husky's own wrapper");
        write(&s.ws.join(".husky/pre-push"), 0o644);
        assert!(says().await);
    }
}
