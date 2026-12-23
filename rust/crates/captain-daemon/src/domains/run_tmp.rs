//! Each agent's own temporary directory. Claude's default, `/tmp/claude-<uid>`, is one for every
//! session of the user, those outside Captain included, and it is the `$TMPDIR` of their commands:
//! a worker overwrote files another session had there (12/23).
//!
//! Which directory a run has is kept in its run directory, where no agent can write. A resumed
//! session gets the one it had, and only a directory named there is ever removed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// In the run directory: the path of the run's temporary directory.
const RECORD: &str = "tmp-dir";
const NAME_LEN: usize = 8;

/// A sweep must not take a directory that a resume is just being given.
static BUSY: Mutex<()> = Mutex::new(());

fn base36(mut n: u32) -> String {
    let mut out = Vec::new();
    loop {
        out.push(char::from_digit(n % 36, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            return out.iter().rev().collect();
        }
    }
}

/// Claude gives a command `<dir>/claude-<uid>` as `$TMPDIR` only up to 44 characters. Beyond that it
/// goes back to the shared directory without a word (2.1.357, Mac mini 12/23). So the names are
/// short, and `/tmp` is not written out as macOS's `/private/tmp`.
fn root_of(uid: u32) -> PathBuf {
    PathBuf::from(format!("/tmp/capi-{}", base36(uid)))
}

/// Where the directories are made. A test's go with its home.
#[must_use]
pub fn root(home: &Path, test: bool) -> PathBuf {
    if test {
        home.join("tmp")
    } else {
        root_of(nix::unistd::geteuid().as_raw())
    }
}

/// The directory recorded in `run_dir`, if it is one this daemon would have made.
fn recorded(run_dir: &Path) -> Option<PathBuf> {
    let dir = PathBuf::from(fs::read_to_string(run_dir.join(RECORD)).ok()?);
    let home = run_dir.parent()?.parent()?;
    let named = dir
        .file_name()?
        .to_str()
        .is_some_and(|n| n.len() == NAME_LEN && n.bytes().all(|b| b.is_ascii_alphanumeric()));
    let ours = [root(home, false), root(home, true)]
        .iter()
        .any(|r| dir.parent() == Some(r.as_path()));
    (named && ours).then_some(dir)
}

fn make(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)
}

/// `dir` is a directory of this user's that nobody else can enter: `/tmp` is open to everyone, who
/// could have put something there first.
fn private(dir: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != nix::unistd::geteuid().as_raw() {
        return Err(io::Error::other(format!(
            "{} is not a directory of this user's",
            dir.display()
        )));
    }
    if m.mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn existing_or_new(dir: &Path) -> io::Result<()> {
    match make(dir) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => private(dir),
        r => r,
    }
}

/// The directory for run `id`: the one of `resumed`, whose session it goes on with, or a new one.
pub fn give(root: &Path, runs_dir: &Path, id: &str, resumed: Option<&str>) -> io::Result<PathBuf> {
    let _busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    existing_or_new(root)?;
    let had = resumed
        .and_then(|r| recorded(&runs_dir.join(r)))
        .filter(|d| d.parent() == Some(root) && existing_or_new(d).is_ok());
    let dir = match had {
        Some(d) => d,
        None => fresh(root, id)?,
    };
    let own = runs_dir.join(id);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&own)?;
    fs::write(own.join(RECORD), dir.display().to_string())?;
    Ok(dir)
}

/// The end of a run's id is random; an earlier part of it when that name is taken.
fn fresh(root: &Path, id: &str) -> io::Result<PathBuf> {
    let mut taken = io::Error::other(format!("no name for a directory in {id}"));
    for end in (NAME_LEN..=id.len()).rev() {
        let Some(name) = id.get(end - NAME_LEN..end).filter(|n| !n.contains('_')) else {
            break;
        };
        let dir = root.join(name);
        match make(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => taken = e,
            Err(e) => return Err(e),
        }
    }
    Err(taken)
}

fn remove(dir: &Path) {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(dir = %dir.display(), error = %e, "temporary directory not removed");
        }
        _ => {}
    }
}

/// Before `run_dir` goes with its task.
pub fn remove_of(run_dir: &Path) {
    let _busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(dir) = recorded(run_dir) {
        remove(&dir);
    }
}

/// Removes the directories of which no run is `needed` any more. The records stay, so that a later
/// resume has the same path again.
pub fn sweep(runs_dir: &Path, needed: impl Fn(&str) -> bool) {
    let _busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    let mut dirs: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for e in fs::read_dir(runs_dir).into_iter().flatten().flatten() {
        if let Some(dir) = recorded(&e.path()) {
            let keep = needed(&e.file_name().to_string_lossy());
            *dirs.entry(dir).or_default() |= keep;
        }
    }
    for (dir, _) in dirs.iter().filter(|(d, keep)| !**keep && d.exists()) {
        remove(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "r_01a2908e76dc72f4808632878dd680cf";
    const B: &str = "r_01a2908e76dc72f4808632878dd680ce";

    #[test]
    fn short_enough_for_claude_whatever_the_user_id() {
        for uid in [0, 501, 99_999, 1_234_567_890, u32::MAX] {
            let tmpdir = format!("{}/12345678/claude-{uid}", root_of(uid).display());
            assert!(tmpdir.len() <= 44, "{tmpdir}");
        }
        assert_eq!(root_of(501), Path::new("/tmp/capi-dx"));
    }

    #[test]
    fn a_resumed_session_keeps_its_directory_and_others_get_their_own() {
        let home = tempfile::tempdir().unwrap();
        let (root, runs) = (root(home.path(), true), home.path().join("runs"));
        let a = give(&root, &runs, A, None).unwrap();
        assert_eq!(a, root.join("8dd680cf"));
        assert_eq!(fs::metadata(&a).unwrap().mode() & 0o777, 0o700);
        fs::write(a.join("x"), "kept").unwrap();
        let again = give(&root, &runs, B, Some(A)).unwrap();
        assert_eq!(again, a);
        assert_eq!(fs::read_to_string(again.join("x")).unwrap(), "kept");
        // The same end of the id, another run.
        let c = give(&root, &runs, "r_11a2908e76dc72f4808632878dd680cf", None).unwrap();
        assert_ne!(c, a);
        // Cleared by the system since: the same path, empty.
        fs::remove_dir_all(&a).unwrap();
        assert_eq!(give(&root, &runs, B, Some(A)).unwrap(), a);
        assert!(a.is_dir());
    }

    #[test]
    fn only_recorded_directories_nobody_needs_are_removed() {
        let home = tempfile::tempdir().unwrap();
        let (root, runs) = (root(home.path(), true), home.path().join("runs"));
        let a = give(&root, &runs, A, None).unwrap();
        give(&root, &runs, B, Some(A)).unwrap();
        let foreign = root.join("99999999");
        fs::create_dir(&foreign).unwrap();
        sweep(&runs, |id| id == B);
        assert!(a.exists());
        sweep(&runs, |_| false);
        assert!(!a.exists() && foreign.exists());

        let outside = home.path().join("12345678");
        fs::create_dir(&outside).unwrap();
        for other in [&outside, &root, &root.join("../12345678")] {
            fs::write(runs.join(A).join(RECORD), other.display().to_string()).unwrap();
            remove_of(&runs.join(A));
            sweep(&runs, |_| false);
            assert!(outside.exists() && foreign.exists());
        }
    }

    #[test]
    fn a_link_somebody_put_there_is_not_followed() {
        let home = tempfile::tempdir().unwrap();
        let elsewhere = home.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        let root = root(home.path(), true);
        std::os::unix::fs::symlink(&elsewhere, &root).unwrap();
        assert!(give(&root, &home.path().join("runs"), A, None).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }
}
