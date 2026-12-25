//! Each agent's own temporary directory. Claude's default, `/tmp/claude-<uid>`, is one for every
//! session of the user, those outside Captain included, and it is the `$TMPDIR` of their commands:
//! a worker overwrote files another session had there (12/23).
//!
//! Which directory a run has is kept in its run directory, where no agent can write. A resumed
//! session gets the one it had, and only a directory named there is ever removed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use super::git::worktrees::is_marked_cache;

/// In the run directory: the path of the run's temporary directory.
const RECORD: &str = "tmp-dir";
const NAME_LEN: usize = 8;
/// Claude gives a command `<dir>/claude-<uid>` as `$TMPDIR` only up to this length.
const MAX_TMPDIR: usize = 44;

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

/// The `$TMPDIR` that Claude gives the sandboxed commands of a session with `dir`, made if need be;
/// `None` when the name is too long for it. For the commands outside the sandbox too: what a test
/// run there wrote to `$TMPDIR` was not to be found inside, so the agent left it again to read a
/// log, and that asked the person (Luke 12/24).
#[must_use]
pub fn of_commands(dir: &Path) -> Option<PathBuf> {
    let uid = nix::unistd::geteuid().as_raw();
    let tmp = dir.join(format!("claude-{uid}"));
    (tmp.as_os_str().len() <= MAX_TMPDIR && existing_or_new(&tmp).is_ok()).then_some(tmp)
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

/// What the runs that had a directory still need of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    Nothing,
    /// All but its huge files and what tools made there and make again.
    Sources,
    /// All but its huge files.
    Small,
    All,
}

/// A command that read its own output wrote 1.7 GB, which stayed for a week after its task was done
/// (real Claude, 12/23). What a later message to the agent may be about is never this big.
const HUGE: u64 = 100 * 1024 * 1024;

/// Removes the files under `dir` over `limit` bytes. Links are not followed.
fn remove_over(dir: &Path, limit: u64) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        // Of the entry itself, also when it is a link.
        let Ok(m) = e.metadata() else { continue };
        if m.is_dir() {
            remove_over(&path, limit);
        } else if m.is_file() && m.len() > limit {
            match fs::remove_file(&path) {
                Ok(()) => {
                    tracing::info!(file = %path.display(), bytes = m.len(), "huge temporary file removed");
                }
                Err(error) => {
                    tracing::warn!(file = %path.display(), %error, "huge temporary file not removed");
                }
            }
        }
    }
}

/// Installed packages, and what a tool marked as a cache that may go at any time. Agents clone and
/// build in their temporary directories too: 4.3 GB in a day and a half (Luke's Mac, 12/25).
fn is_made_again(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n == "node_modules") || is_marked_cache(dir)
}

/// Where what goes is put first, beside the directories: deleting it may take a while, and a run
/// that starts meanwhile must not wait for that.
const GOING: &str = ".going";

/// Moves the directories under `dir` that are made again to `going`. Links are not followed.
fn move_made_again(dir: &Path, going: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        // Of the entry itself, also when it is a link.
        let Ok(m) = e.metadata() else { continue };
        if !m.is_dir() {
            continue;
        }
        if !is_made_again(&path) {
            move_made_again(&path, going);
            continue;
        }
        // No two that exist share it.
        let to = going.join(m.ino().to_string());
        let moved = existing_or_new(going).and_then(|()| fs::rename(&path, to));
        match moved {
            Ok(()) => tracing::info!(dir = %path.display(), "temporary build output removed"),
            Err(error) => {
                tracing::warn!(dir = %path.display(), %error, "temporary build output not removed");
            }
        }
    }
}

/// Removes the directories of which no run needs anything any more, and the huge files of those that
/// are only kept. The records stay, so that a later resume has the same path again.
pub fn sweep(runs_dir: &Path, need: impl Fn(&str) -> Need) {
    sweep_over(runs_dir, need, HUGE);
}

fn sweep_over(runs_dir: &Path, need: impl Fn(&str) -> Need, huge: u64) {
    let busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    let mut dirs: BTreeMap<PathBuf, Need> = BTreeMap::new();
    for e in fs::read_dir(runs_dir).into_iter().flatten().flatten() {
        if let Some(dir) = recorded(&e.path()) {
            let need = need(&e.file_name().to_string_lossy());
            let most = dirs.entry(dir).or_insert(need);
            *most = need.max(*most);
        }
    }
    for (dir, need) in dirs.iter().filter(|(d, _)| d.exists()) {
        match need {
            Need::Nothing => remove(dir),
            Need::Sources => {
                if let Some(root) = dir.parent() {
                    move_made_again(dir, &root.join(GOING));
                }
                remove_over(dir, huge);
            }
            Need::Small => remove_over(dir, huge),
            Need::All => {}
        }
    }
    drop(busy);
    // Also what a daemon that died here had left.
    for root in dirs
        .keys()
        .filter_map(|d| d.parent())
        .collect::<BTreeSet<_>>()
    {
        remove(&root.join(GOING));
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
            assert!(tmpdir.len() <= MAX_TMPDIR, "{tmpdir}");
        }
        assert_eq!(root_of(501), Path::new("/tmp/capi-dx"));
    }

    #[test]
    fn commands_outside_the_sandbox_get_the_same_directory() {
        let long = tempfile::tempdir().unwrap();
        let deep = long
            .path()
            .join("a-name-that-is-longer-than-claude-takes-it");
        fs::create_dir(&deep).unwrap();
        assert_eq!(of_commands(&deep), None);
        let short = PathBuf::from(format!("/tmp/capi-t{}", std::process::id()));
        make(&short).unwrap();
        let dir = of_commands(&short).unwrap();
        assert!(dir.is_dir() && dir.starts_with(&short));
        assert_eq!(of_commands(&short), Some(dir));
        fs::remove_dir_all(&short).unwrap();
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
        sweep(&runs, |id| if id == B { Need::All } else { Need::Nothing });
        assert!(a.exists());
        sweep(&runs, |_| Need::Nothing);
        assert!(!a.exists() && foreign.exists());

        let outside = home.path().join("12345678");
        fs::create_dir(&outside).unwrap();
        for other in [&outside, &root, &root.join("../12345678")] {
            fs::write(runs.join(A).join(RECORD), other.display().to_string()).unwrap();
            remove_of(&runs.join(A));
            sweep(&runs, |_| Need::Nothing);
            assert!(outside.exists() && foreign.exists());
        }
    }

    #[test]
    fn a_kept_directory_loses_its_huge_files_only() {
        let home = tempfile::tempdir().unwrap();
        let (root, runs) = (root(home.path(), true), home.path().join("runs"));
        let a = give(&root, &runs, A, None).unwrap();
        give(&root, &runs, B, Some(A)).unwrap();
        let tasks = a.join("tasks");
        fs::create_dir(&tasks).unwrap();
        fs::write(tasks.join("big.output"), "x".repeat(11)).unwrap();
        fs::write(tasks.join("small.output"), "x".repeat(10)).unwrap();
        let elsewhere = home.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::write(elsewhere.join("big"), "x".repeat(11)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, a.join("dir")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("big"), a.join("file")).unwrap();
        // One of the two that share it still runs.
        let one = |id: &str| if id == B { Need::All } else { Need::Nothing };
        sweep_over(&runs, one, 10);
        assert!(tasks.join("big.output").exists());
        sweep_over(&runs, |_| Need::Small, 10);
        assert!(!tasks.join("big.output").exists());
        assert!(tasks.join("small.output").exists());
        assert!(elsewhere.join("big").exists());
    }

    #[test]
    fn what_tools_make_again_goes_once_the_task_is_finished() {
        let home = tempfile::tempdir().unwrap();
        let (root, runs) = (root(home.path(), true), home.path().join("runs"));
        let a = give(&root, &runs, A, None).unwrap();
        let clone = a.join("claude-501/clone");
        let put = |path: &str, text: &str| {
            let at = clone.join(path);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, text).unwrap();
        };
        put(
            "target/CACHEDIR.TAG",
            "Signature: 8a477f597d28d172789f06886806bc55",
        );
        put("target/debug/app", "x");
        put("site/node_modules/a/node_modules/b/index.js", "x");
        put("site/index.js", "unsaved");
        put("dist/app.js", "x");
        let person = home.path().join("person/node_modules");
        fs::create_dir_all(&person).unwrap();
        std::os::unix::fs::symlink(&person, clone.join("node_modules")).unwrap();
        sweep(&runs, |_| Need::Small);
        assert!(clone.join("target/debug/app").exists());
        sweep(&runs, |_| Need::Sources);
        assert!(!clone.join("target").exists() && !clone.join("site/node_modules").exists());
        for kept in ["site/index.js", "dist/app.js", "node_modules"] {
            assert!(clone.join(kept).exists(), "{kept}");
        }
        assert!(!root.join(GOING).exists());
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
