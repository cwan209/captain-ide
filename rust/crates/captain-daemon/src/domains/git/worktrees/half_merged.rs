//! A merge in a task's worktree that git broke off while it wrote the files: a full disk, a power
//! cut. The files stay, and every later merge is refused because they are in the way, so the
//! subtask's work never got in, long after there was room again (exploratory MR48, 12/23).

use std::path::Path;

use captain_protocol::CaptainError;

use super::{Worktrees, internal};
use crate::domains::git::checkout_state::half_way;
use crate::domains::git::cmd::{GitOptions, GitPin};
use crate::domains::git::fast_forward::put_back;
use crate::domains::git::hiccup::{is_hiccup, looked};
use crate::domains::proc::Output;

impl Worktrees {
    /// `args`, a merge of `from` into the worktree `cwd`, all of it or nothing. What an earlier one
    /// left is taken away first, and only that: a file goes when it holds what this merge would
    /// write there, or the beginning of it.
    ///
    /// An error while someone else is in the middle of something there: `merge --abort` took away
    /// what a person had resolved by hand, as a card had told them to (exploratory MR49).
    pub(super) async fn merge_whole(
        &self,
        cwd: &Path,
        from: &str,
        args: &[&str],
    ) -> Result<Output, CaptainError> {
        let opts = self.git_options(cwd);
        if began_here(&opts) {
            let undone = self.raw(cwd, &["merge", "--abort"]).await;
            looked(cwd, &undone)?;
        }
        if let Some(state) = half_way(cwd, &opts).await {
            return Err(internal(state));
        }
        let first = self.raw(cwd, args).await;
        if first.code == 0 || !self.take_back(cwd, from).await || is_hiccup(cwd, &first) {
            return Ok(first);
        }
        Ok(self.raw(cwd, args).await)
    }

    /// `false`: nothing to take back, or it could not be done now.
    async fn take_back(&self, cwd: &Path, from: &str) -> bool {
        let merging = ["rev-parse", "--verify", "--quiet", "MERGE_HEAD"];
        // A conflict: git finished what it does, and `merge --abort` undoes it.
        if self.raw(cwd, &merging).await.code == 0 {
            return false;
        }
        let Ok(Ok(sha)) = self.merged_commit(cwd, "HEAD", from, None, "merged").await else {
            return false;
        };
        match put_back(cwd, "HEAD", &sha, &self.git_options(cwd)).await {
            Ok(()) => true,
            Err(left) => {
                tracing::warn!(cwd = %cwd.display(), ?left, "could not undo an unfinished merge");
                false
            }
        }
    }
}

/// How `merge_one` names its merges: `Merge captain/t_1`. Git's own say `Merge branch 'x'`.
fn is_ours(message: &str) -> bool {
    let first = message.lines().next().unwrap_or_default();
    first
        .strip_prefix("Merge ")
        .is_some_and(|of| !of.trim().is_empty() && !of.trim().contains(' '))
}

/// Whether a merge of Captain's own is unfinished there: it was cut off.
fn began_here(opts: &GitOptions) -> bool {
    let Some(GitPin::At { git_dir, .. }) = &opts.pin else {
        return false;
    };
    git_dir.join("MERGE_HEAD").exists()
        && std::fs::read_to_string(git_dir.join("MERGE_MSG")).is_ok_and(|m| is_ours(&m))
}

#[cfg(test)]
mod tests {
    use captain_core::TaskIntent;
    use serde_json::json;

    use crate::testkit::{Harness, commit_file, create, set_intent, sh_git};

    /// What a full disk leaves: some files whole, one begun, one deleted, the index as before.
    #[tokio::test]
    async fn files_of_a_merge_that_broke_off_are_not_in_the_way() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"}));
        let wr = h.domains.worktrees.ensure(&root.id).await.unwrap();
        let dir = std::path::Path::new(&wr.path);
        commit_file(dir, "old.txt", "old\n");
        commit_file(dir, "gone.txt", "gone\n");
        let kid = create(&h.store, json!({"title": "kid", "parentId": root.id}));
        let wk = h.domains.worktrees.ensure(&kid.id).await.unwrap();
        let kid_dir = std::path::Path::new(&wk.path);
        sh_git(kid_dir, &["rm", "-q", "gone.txt"]);
        commit_file(kid_dir, "old.txt", "new\n");
        commit_file(kid_dir, "whole.txt", "whole\n");
        commit_file(kid_dir, "begun.txt", "one\ntwo\n");

        std::fs::write(dir.join("old.txt"), "ne").unwrap();
        std::fs::write(dir.join("whole.txt"), "whole\n").unwrap();
        std::fs::write(dir.join("begun.txt"), "one\nt").unwrap();
        std::fs::remove_file(dir.join("gone.txt")).unwrap();
        std::fs::write(dir.join("notes.txt"), "someone's\n").unwrap();

        set_intent(&h.store, &kid.id, TaskIntent::Done);
        let left = h.domains.worktrees.integrate(&root.id).await.unwrap();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(sh_git(dir, &["status", "--porcelain"]), "?? notes.txt");
        let begun = std::fs::read_to_string(dir.join("begun.txt")).unwrap();
        assert_eq!(begun, "one\ntwo\n");
    }

    /// Someone's own file in the way is still theirs, and still told.
    #[tokio::test]
    async fn a_file_of_someones_own_stays() {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"}));
        let wr = h.domains.worktrees.ensure(&root.id).await.unwrap();
        let kid = create(&h.store, json!({"title": "kid", "parentId": root.id}));
        let wk = h.domains.worktrees.ensure(&kid.id).await.unwrap();
        commit_file(std::path::Path::new(&wk.path), "a.txt", "a\n");
        commit_file(std::path::Path::new(&wk.path), "b.txt", "b\n");
        let mine = std::path::Path::new(&wr.path).join("a.txt");
        std::fs::write(&mine, "mine\n").unwrap();

        set_intent(&h.store, &kid.id, TaskIntent::Done);
        let left = h.domains.worktrees.integrate(&root.id).await.unwrap();
        assert!(left[0].detail.contains("a.txt"), "{left:?}");
        assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine\n");
    }

    /// A merge under way in the parent's worktree, both sides changed `same.txt`, and a finished
    /// subtask that waits.
    async fn under_way(message: &[&str]) -> (Harness, std::path::PathBuf, String) {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({"title": "root"}));
        let wr = h.domains.worktrees.ensure(&root.id).await.unwrap();
        let dir = std::path::PathBuf::from(&wr.path);
        let own = sh_git(&dir, &["branch", "--show-current"]);
        sh_git(&dir, &["checkout", "-q", "-b", "other"]);
        commit_file(&dir, "same.txt", "one\n");
        sh_git(&dir, &["checkout", "-q", &own]);
        commit_file(&dir, "same.txt", "two\n");
        let kid = create(&h.store, json!({"title": "kid", "parentId": root.id}));
        let wk = h.domains.worktrees.ensure(&kid.id).await.unwrap();
        commit_file(std::path::Path::new(&wk.path), "a.txt", "a\n");
        let me = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let merge = [&me[..], &["merge", "-q"], message, &["other"]].concat();
        let mut git = std::process::Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                git.env_remove(k);
            }
        }
        let out = git.args(&merge).current_dir(&dir).output().unwrap();
        assert!(!out.status.success());
        set_intent(&h.store, &kid.id, TaskIntent::Done);
        (h, dir, root.id)
    }

    #[tokio::test]
    async fn a_merge_someone_resolves_by_hand_is_left_alone() {
        let (h, dir, root) = under_way(&[]).await;
        std::fs::write(dir.join("same.txt"), "one and two\n").unwrap();
        sh_git(&dir, &["add", "same.txt"]);
        let e = h.domains.worktrees.integrate(&root).await.unwrap_err();
        let said = &e.body.message;
        assert!(said.contains("in the middle of a merge"), "{said}");
        let kept = std::fs::read_to_string(dir.join("same.txt")).unwrap();
        assert_eq!(kept, "one and two\n");

        sh_git(&dir, &["commit", "-q", "--no-edit"]);
        let left = h.domains.worktrees.integrate(&root).await.unwrap();
        assert!(left.is_empty(), "{left:?}");
    }

    #[tokio::test]
    async fn a_merge_of_captains_own_that_was_cut_off_is_begun_anew() {
        let (h, dir, root) = under_way(&["-m", "Merge captain/t_1"]).await;
        let left = h.domains.worktrees.integrate(&root).await.unwrap();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(sh_git(&dir, &["status", "--porcelain"]), "");
    }
}
