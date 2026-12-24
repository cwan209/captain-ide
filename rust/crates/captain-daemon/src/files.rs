//! Writing the daemon's own state files: whole or not at all, and for the person's eyes only.

use std::collections::HashMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use serde::Serialize;

use crate::runtime::private_dir;

/// Replaces `path` with `content`, mode 0600. The bytes are on disk before the rename publishes
/// them: without that a power cut can leave the new name on an empty file, and with it every
/// sign-in or token it held is gone. Each call has its own temporary file, so two writers at once
/// never publish each other's half.
pub fn write_private(path: &Path, content: &[u8]) -> std::io::Result<()> {
    replace(path, content, true)
}

fn replace(path: &Path, content: &[u8], sync: bool) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let write = || {
        // One left by a crashed daemon that had this process id.
        match std::fs::remove_file(&tmp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(content)?;
        if sync {
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// [`write_private`] with `value` as one line of JSON.
pub fn write_private_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> std::io::Result<()> {
    let mut body = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    body.push(b'\n');
    write_private(path, &body)
}

/// What [`keep`] could not write, newest content only.
fn owed() -> MutexGuard<'static, HashMap<PathBuf, Vec<u8>>> {
    static OWED: OnceLock<Mutex<HashMap<PathBuf, Vec<u8>>>> = OnceLock::new();
    OWED.get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Replaces a file that only the next daemon reads (`None`: removes it). This one goes on when that
/// fails, but what the file should say is written once the disk takes it again ([`settle`]): after
/// a full disk the daemon restarts itself, and what a busy agent had been told meanwhile was gone
/// (exploratory round 120, 12/24). `sync` as in [`write_private`]; not for what is written often.
pub fn keep(path: &Path, content: Option<Vec<u8>>, sync: bool) -> std::io::Result<()> {
    let mut owed = owed();
    // Held on only against `settle`, which must not put older content over this.
    let guard = if owed.remove(path).is_some() {
        Some(owed)
    } else {
        drop(owed);
        None
    };
    let Some(content) = content else {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    replace(path, &content, sync).inspect_err(|_| {
        guard
            .unwrap_or_else(self::owed)
            .insert(path.to_owned(), content);
    })
}

/// [`keep`] with `value` as JSON.
pub fn keep_json<T: Serialize + ?Sized>(path: &Path, value: &T, sync: bool) -> std::io::Result<()> {
    let body = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    keep(path, Some(body), sync)
}

/// What [`keep`] was last given for `path`, also when the disk refused it.
pub fn kept(path: &Path) -> std::io::Result<Vec<u8>> {
    if let Some(content) = owed().get(path) {
        return Ok(content.clone());
    }
    std::fs::read(path)
}

/// Writes what [`keep`] could not write below `home`.
pub fn settle(home: &Path) {
    owed().retain(|path, content| {
        if !path.starts_with(home) {
            return true;
        }
        // There may have been no room for the directory either.
        let made = path.parent().is_none_or(|dir| private_dir(dir).is_ok());
        let written = made && replace(path, content, true).is_ok();
        if written {
            tracing::info!(file = %path.display(), "written now that the disk takes it");
        }
        !written
    });
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).unwrap();
        entries
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[test]
    fn replaces_the_file_and_closes_it_to_others() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("state.json");
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private_json(&file, &["new"]).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "[\"new\"]\n");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(names(dir.path()), ["state.json"]);
    }

    #[test]
    fn a_write_that_fails_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("state.json");
        std::fs::create_dir(&taken).unwrap();
        assert!(write_private(&taken, b"x").is_err());
        assert_eq!(names(dir.path()), ["state.json"]);
    }

    #[test]
    fn what_could_not_be_kept_is_written_later() {
        let dir = tempfile::tempdir().unwrap();
        let at = |n: &str| dir.path().join(n);
        for n in ["a", "b", "c", "dir/d"] {
            std::fs::create_dir_all(at(n)).unwrap();
            assert!(keep_json(&at(n), &["old"], false).is_err());
        }
        settle(dir.path());
        assert!(at("a").is_dir(), "the disk still refuses it");
        assert_eq!(kept(&at("a")).unwrap(), b"[\"old\"]");
        for n in ["a", "b", "c"] {
            std::fs::remove_dir(at(n)).unwrap();
        }
        std::fs::remove_dir_all(at("dir")).unwrap();
        keep_json(&at("b"), &["new"], true).unwrap();
        keep(&at("c"), None, false).unwrap();
        settle(Path::new("/elsewhere"));
        assert!(!at("a").exists());
        settle(dir.path());
        let read = |n: &str| std::fs::read_to_string(at(n)).unwrap();
        assert_eq!(
            (read("a").as_str(), read("b").as_str()),
            ("[\"old\"]", "[\"new\"]")
        );
        let mut left = names(dir.path());
        left.sort();
        assert_eq!(left, ["a", "b", "dir"]);
        assert_eq!(read("dir/d"), "[\"old\"]");
        assert!(!owed().keys().any(|p| p.starts_with(dir.path())));
    }

    #[test]
    fn writers_at_once_never_mix() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("atl.json");
        std::thread::scope(|s| {
            for i in 0..8u8 {
                let f = &f;
                s.spawn(move || {
                    let body = vec![b'a' + i; 64 * 1024];
                    for _ in 0..20 {
                        write_private(f, &body).unwrap();
                    }
                });
            }
        });
        let got = std::fs::read(&f).unwrap();
        assert_eq!(got.len(), 64 * 1024);
        assert!(got.iter().all(|b| *b == got[0]), "two writers mixed");
        assert_eq!(names(dir.path()), ["atl.json"]);
    }
}
