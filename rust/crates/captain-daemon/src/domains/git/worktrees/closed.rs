//! A folder the system does not let Captain read. On a Mac that is what refusing "capi would like to
//! access files in your Documents folder" leaves behind, and the person's own terminal still reads
//! it. Without this a closed workspace looked empty, and a closed repository looked missing.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use captain_protocol::{CaptainError, ErrorCode};

/// The folder, or the `.git` in it, that may not be read. Blocking: macOS may ask the person first.
pub(super) fn closed(dir: &Path) -> Option<PathBuf> {
    [dir.to_path_buf(), dir.join(".git")]
        .into_iter()
        .find(|d| std::fs::read_dir(d).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied))
}

/// `closed` as the refusal. Not `validation`: another --repo would not help, so callers keep the
/// hint.
pub(super) async fn check_open(dir: &Path) -> Result<(), CaptainError> {
    let dir = dir.to_path_buf();
    match tokio::task::spawn_blocking(move || closed(&dir)).await {
        Ok(Some(shut)) => Err(refuse(&shut)),
        _ => Ok(()),
    }
}

/// `capi doctor` and Captain.app look for "Captain may not read" (captain-cli `upkeep/checks.rs`,
/// captain-desktop `views/problem.rs`).
fn refuse(dir: &Path) -> CaptainError {
    CaptainError::new(
        ErrorCode::Internal,
        format!("Captain may not read {}", dir.display()),
    )
    .with_hint(if cfg!(target_os = "macos") {
        "allow it in System Settings > Privacy & Security > Files and Folders, then: capi daemon restart"
    } else {
        "give the user the daemon runs as access to it (ls -ld shows who has it)"
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[tokio::test]
    async fn a_folder_that_may_not_be_read_is_named() {
        let d = tempfile::tempdir().unwrap();
        let repo = d.path().join("shop");
        let git = repo.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        assert!(check_open(&repo).await.is_ok());
        assert!(check_open(&d.path().join("missing")).await.is_ok());

        let mode = |p: &Path, m| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        };
        for shut in [&git, &repo] {
            mode(shut, 0o000);
            // Root reads everything: nothing to see there.
            let root = std::fs::read_dir(shut).is_ok();
            let said = check_open(&repo).await;
            mode(shut, 0o755);
            if root {
                return;
            }
            let e = said.unwrap_err();
            assert_eq!(
                e.body.message,
                format!("Captain may not read {}", shut.display())
            );
        }
    }
}
