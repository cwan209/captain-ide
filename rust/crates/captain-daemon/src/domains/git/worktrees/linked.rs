//! Folders of other tasks that a task's text names ("put the new version back in <folder>"). Its
//! worker may write there from inside its sandbox, so replacing a file another task made takes no
//! card (Luke 12/22: "Too noisy"). Those folders have no git, so before each run Captain copies
//! them: whatever the worker overwrites or deletes there can be taken back.

use std::path::{Path, PathBuf};
use std::{fs, io};

use captain_protocol::CaptainError;

use super::Worktrees;
use super::artifacts::id_tail;
use crate::clock::{iso_from_ms, ms_from_iso};

/// Copies are cheap where the file system clones files (macOS); elsewhere, and for a folder with
/// more than this, the worker asks as it did before.
const MAX_FILES: usize = 10_000;
const MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// How long a copy is kept.
const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;

/// Told to a worker with such folders, before their paths.
pub const LINKED_FOLDERS: &str = "Your task names these folders of other tasks. You may change files in them from inside your sandbox, without asking; change only what your task calls for there:";

/// The 8 hex digits that end the name of a folder Captain made.
fn tail_of(name: &str) -> Option<&str> {
    let (_, tail) = name.rsplit_once('-')?;
    (tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit())).then_some(tail)
}

impl Worktrees {
    /// The folders of other trees without a repository that `task` or a task above it names, by
    /// path, folder name or task id. `busy`: where runs work now. A folder in use is left out,
    /// since what is written there after the copy could be lost.
    pub fn linked_folders(
        &self,
        task: &str,
        first_message: &str,
        busy: &[String],
    ) -> Result<Vec<PathBuf>, CaptainError> {
        let mut text = first_message.to_owned();
        let mut next = Some(task.to_owned());
        let mut root = String::new();
        while let Some(id) = next {
            let t = self.d.store.query(|c| c.task_get(&id))?.task.task;
            for part in [&t.title, &t.brief, &t.acceptance] {
                text.push('\n');
                text.push_str(part);
            }
            root = t.id;
            next = t.parent_id;
        }
        let mut out = Vec::new();
        for entry in fs::read_dir(self.artifacts_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            // `file_type` does not follow a link: one would open wherever it leads.
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            let Some(tail) = tail_of(&name).filter(|t| is_dir && text.contains(*t)) else {
                continue;
            };
            let path = entry.path();
            // A folder of the person's own can look the same by chance.
            let of_task = self
                .d
                .store
                .query(|c| c.task_get(&format!("t_{tail}")))
                .is_ok_and(|g| g.task.task.no_repo);
            let in_use = busy.iter().any(|b| Path::new(b).starts_with(&path));
            if of_task && !in_use && tail != id_tail(&root) {
                out.push(path);
            }
        }
        out.sort();
        Ok(out)
    }
}

/// Copies `folder` into `store` as it is now, and drops copies past their time. `None` when it is
/// too large or could not be copied whole: it must not be opened then.
pub fn keep_copy(folder: &Path, store: &Path, now_ms: i64) -> Option<PathBuf> {
    prune(store, now_ms);
    let stamp = iso_from_ms(now_ms).replace(':', "");
    let to = store.join(format!("{stamp}-{}", folder.file_name()?.to_string_lossy()));
    let mut left = (MAX_FILES, MAX_BYTES);
    if let Err(e) = copy_dir(folder, &to, &mut left) {
        tracing::info!(folder = %folder.display(), error = %e, "no copy, so the folder stays closed");
        let _ = fs::remove_dir_all(&to);
        return None;
    }
    Some(to)
}

fn copy_dir(from: &Path, to: &Path, left: &mut (usize, u64)) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, dest) = (entry.file_type()?, to.join(entry.file_name()));
        let bytes = if kind.is_file() {
            entry.metadata()?.len()
        } else {
            0
        };
        let (Some(files), Some(room)) = (left.0.checked_sub(1), left.1.checked_sub(bytes)) else {
            return Err(io::Error::other("too large to copy"));
        };
        *left = (files, room);
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest, left)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, dest)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), dest)?;
        }
        // A socket or a pipe holds nothing to keep.
    }
    Ok(())
}

/// The time in the name says when the copy was made; its files keep older dates.
fn prune(store: &Path, now_ms: i64) {
    for entry in fs::read_dir(store).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // `2026-12-22T232805.000Z-<folder>`
        let made = name.split_once("Z-").and_then(|(s, _)| {
            let (day, time) = s.split_once('T')?;
            let (h, rest) = (time.get(..2)?, time.get(2..)?);
            let (m, s) = (rest.get(..2)?, rest.get(2..)?);
            ms_from_iso(&format!("{day}T{h}:{m}:{s}Z"))
        });
        if made.is_some_and(|at| now_ms - at > KEEP_MS) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{slice, sync::Arc};

    use serde_json::json;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{create, init_repo, runtime_at, store};

    #[test]
    fn only_folders_the_task_names_and_nobody_works_in() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        init_repo(&ws);
        let st = store(&runtime_at(&dir.path().join("home")));
        let wt = Worktrees::new(WorktreeDeps {
            store: Arc::clone(&st),
            workspace: ws,
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        let folder = |title: &str| {
            let t = create(&st, json!({"title": title, "noRepo": true}));
            let path = PathBuf::from(wt.plain_dir(&t));
            fs::create_dir_all(&path).unwrap();
            (t, path)
        };
        let (report, named) = folder("report");
        let (_, other) = folder("other");
        fs::create_dir_all(wt.artifacts_dir().join("mine-20261222")).unwrap();
        let brief = format!("Update {}/R.html, not mine-20261222", named.display());
        let t = create(&st, json!({"title": "new", "noRepo": true, "brief": brief}));
        let own = PathBuf::from(wt.plain_dir(&t));
        fs::create_dir_all(&own).unwrap();
        let sub = create(&st, json!({"title": "part", "parentId": t.id}));

        let of = |id: &str, said: &str, busy: &[String]| wt.linked_folders(id, said, busy).unwrap();
        assert_eq!(of(&t.id, "", &[]), slice::from_ref(&named));
        assert_eq!(
            of(&sub.id, "", &[]),
            slice::from_ref(&named),
            "from the task above"
        );
        assert_eq!(
            of(&t.id, &t.id, &[]),
            slice::from_ref(&named),
            "never its own"
        );
        assert!(of(&t.id, "", &[named.display().to_string()]).is_empty());
        assert!(of(&report.id, "", &[]).is_empty());
        assert_eq!(of(&report.id, &other.display().to_string(), &[]), [other]);
    }

    #[test]
    fn a_copy_is_whole_and_goes_after_its_time() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, store) = (dir.path().join("report-0a1b2c3d"), dir.path().join("kept"));
        fs::create_dir_all(folder.join("img")).unwrap();
        fs::write(folder.join("R.html"), "old").unwrap();
        fs::write(folder.join("img/a.svg"), "a").unwrap();
        std::os::unix::fs::symlink("R.html", folder.join("latest")).unwrap();
        let now = 1_797_000_000_000;
        let kept = keep_copy(&folder, &store, now).unwrap();
        fs::write(folder.join("R.html"), "new").unwrap();
        assert_eq!(fs::read_to_string(kept.join("R.html")).unwrap(), "old");
        assert_eq!(fs::read_to_string(kept.join("img/a.svg")).unwrap(), "a");
        assert_eq!(
            fs::read_link(kept.join("latest")).unwrap(),
            Path::new("R.html")
        );

        keep_copy(&folder, &store, now + KEEP_MS).unwrap();
        assert!(kept.exists());
        keep_copy(&folder, &store, now + KEEP_MS + 1000).unwrap();
        assert!(!kept.exists());
    }

    #[test]
    fn a_folder_too_large_leaves_no_half_copy() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a"), dir.path().join("b"));
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("x"), "12345").unwrap();
        assert!(copy_dir(&from, &to, &mut (10, 4)).is_err());
        assert!(copy_dir(&from, &to, &mut (0, 10)).is_err());
        assert!(copy_dir(&from, &to, &mut (1, 5)).is_ok());
    }
}
