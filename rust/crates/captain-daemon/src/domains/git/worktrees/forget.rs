//! Taking git's registration of one worktree away once its directory is gone. `git worktree prune`
//! does that for every directory that is not there at this moment: another task's while Captain's
//! folder is moved, the person's own on a disk that is not plugged in. Put back, git knew none of
//! them any more (exploratory LD72, 12/24).

use std::path::Path;

use captain_protocol::CaptainError;

use super::cleanup::remove_all;
use super::internal;
use super::pin::pin_repo;
use crate::domains::git::cmd::GitPin;

/// Drops what `repo` still registers for `path`: under its own name, wherever it was, or under
/// another one (a picked trial variant keeps the first). One whose directory is there stays, and
/// so does one somebody locked.
pub(super) fn forget_gone(repo: &Path, path: &Path) -> Result<(), CaptainError> {
    let Ok(GitPin::At { common_dir, .. }) = pin_repo(repo) else {
        return Ok(());
    };
    let dir = common_dir.join("worktrees");
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(internal(format!("{}: {e}", dir.display()))),
    };
    let link = path.join(".git");
    for admin in entries.flatten().map(|e| e.path()) {
        if !std::fs::symlink_metadata(&admin).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        // Git writes a relative one when `worktree.useRelativePaths` is set.
        let back = std::fs::read_to_string(admin.join("gitdir"))
            .ok()
            .map(|b| admin.join(b.trim()));
        let ours = admin.file_name() == path.file_name() || back.as_deref() == Some(&link);
        let there = back
            .as_deref()
            .is_some_and(|b| std::fs::symlink_metadata(b).is_ok());
        if ours && !there && !admin.join("locked").exists() {
            remove_all(&admin)?;
            tracing::info!(admin = %admin.display(), "forgot a worktree whose directory is gone");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::tests::fx;
    use super::*;
    use crate::testkit::{create, sh_git};

    #[tokio::test]
    async fn a_start_leaves_the_registrations_of_others_that_are_away() {
        let f = fx();
        let repo = f.wt.workspace().to_path_buf();
        let away = create(&f.store, json!({"title": "away"}));
        let path = f.wt.ensure(&away.id).await.unwrap().path;
        let moved = format!("{path}-moved");
        std::fs::write(Path::new(&path).join("new.txt"), "not committed").unwrap();
        // The person's own, on a disk that is not plugged in.
        let own = repo.with_file_name("own");
        let own_s = own.to_string_lossy().into_owned();
        sh_git(&repo, &["worktree", "add", "-q", "-b", "mine", &own_s]);
        let unplugged = repo.with_file_name("own-unplugged");
        std::fs::rename(&path, &moved).unwrap();
        std::fs::rename(&own, &unplugged).unwrap();

        let other = create(&f.store, json!({"title": "other"}));
        let made = f.wt.ensure(&other.id).await.unwrap().path;
        f.wt.remove(Path::new(&made), true).await.unwrap();

        std::fs::rename(&moved, &path).unwrap();
        std::fs::rename(&unplugged, &own).unwrap();
        assert!(!f.wt.ensure(&away.id).await.unwrap().created);
        let dirty = f.wt.dirty_files(Path::new(&path)).await.unwrap();
        assert_eq!(dirty, ["new.txt"]);
        sh_git(&own, &["status"]);
    }

    #[tokio::test]
    async fn a_directory_deleted_by_hand_is_made_again() {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let path = f.wt.ensure(&t.id).await.unwrap().path;
        std::fs::remove_dir_all(&path).unwrap();
        assert!(f.wt.ensure(&t.id).await.unwrap().created);
    }
}
