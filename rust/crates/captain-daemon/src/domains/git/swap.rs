//! Puts new versions of files into the person's checkout one at a time, each only where the file is
//! still the one that was looked at (exploratory G36, 12/22). Git looks once, at the start, and
//! then writes for as long as it takes: what the person saved meanwhile was replaced without a word.
//!
//! The new files are written beside the checkout first, which is all of the slow work. Then each
//! old file is moved aside, looked at again where nobody else can reach it, and the new one linked
//! into its place, which fails when something is there. The old files stay until the end, so what
//! was done can be taken back in the same careful way, also by the next daemon.

use std::io::{Error, ErrorKind, Result};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Between two of these many files other work of the daemon gets a turn.
const TURN: usize = 200;

/// What tells one state of a file from another without reading it. Moving or linking a file
/// changes none of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    ino: u64,
    size: u64,
    mode: u32,
    mtime: i64,
    nsec: i64,
}

/// `None` also for a directory: it is in the way of a file, and no version of one.
fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::symlink_metadata(p).ok().filter(|m| !m.is_dir())?;
    Some(Stamp {
        ino: m.ino(),
        size: m.size(),
        mode: m.mode(),
        mtime: m.mtime(),
        nsec: m.mtime_nsec(),
    })
}

/// A path the new commit changes: `old` is `None` when it adds it, `new` when it deletes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    path: String,
    /// As git says it: `A`, `D`, `M` or `T`.
    how: char,
    old: Option<Stamp>,
    new: Option<Stamp>,
}

/// Files on their way into `repo`. `stage` has them in `new/`, and gets the old ones in `old/`.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Swap {
    repo: PathBuf,
    stage: PathBuf,
    entries: Vec<Entry>,
}

impl Swap {
    /// Where the new versions have to be before [`Self::staged`].
    pub fn new_files(stage: &Path) -> PathBuf {
        stage.join("new")
    }

    /// Whether files can be moved and linked between the two: not across disks, nor where the file
    /// system has no links.
    pub fn possible(repo: &Path, stage: &Path) -> bool {
        let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
        let (a, b) = (stage.join("probe"), stage.join("probe-link"));
        dev(repo).is_some()
            && dev(repo) == dev(stage)
            && std::fs::write(&a, "").is_ok()
            && std::fs::hard_link(&a, &b).is_ok()
    }

    /// Notes what `files` are in `repo` now. Whether that is what they should be is to be asked
    /// after this: a change made in between is then seen by one of the two.
    pub fn look(repo: &Path, stage: &Path, files: impl Iterator<Item = (String, char)>) -> Self {
        let entries = files.map(|(path, how)| Entry {
            how,
            old: stamp(&repo.join(&path)),
            new: None,
            path,
        });
        Self {
            entries: entries.collect(),
            repo: repo.to_path_buf(),
            stage: stage.to_path_buf(),
        }
    }

    /// The new versions are written. False when what is there does not fit what git said, on
    /// either side: then nothing may be moved.
    pub fn staged(&mut self) -> bool {
        let new = Self::new_files(&self.stage);
        for e in &mut self.entries {
            e.new = stamp(&new.join(&e.path));
        }
        self.entries
            .iter()
            .all(|e| e.old.is_none() == (e.how == 'A') && e.new.is_none() == (e.how == 'D'))
    }

    pub fn save(&self) -> Result<()> {
        std::fs::write(self.stage.join("plan"), serde_json::to_vec(self)?)
    }

    pub fn saved(stage: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(stage.join("plan")).ok()?).ok()
    }

    fn at(&self, dir: &str, e: &Entry) -> PathBuf {
        self.stage.join(dir).join(&e.path)
    }

    /// Puts the new versions in; `Some`: a file that somebody else changed, where it stopped.
    pub async fn put_in(&self) -> Result<Option<String>> {
        // What goes makes room for what comes: a directory can take a file's place.
        let goes = self.entries.iter().filter(|e| e.new.is_none());
        let comes = self.entries.iter().filter(|e| e.new.is_some());
        for (i, e) in goes.chain(comes).enumerate() {
            if i % TURN == 0 {
                tokio::task::yield_now().await;
            }
            if !self.put_one(e)? {
                return Ok(Some(e.path.clone()));
            }
        }
        // An editor that had the old file open may have written to it after it was moved.
        let late = self
            .entries
            .iter()
            .find(|e| e.old.is_some() && stamp(&self.at("old", e)) != e.old);
        Ok(late.map(|e| e.path.clone()))
    }

    fn put_one(&self, e: &Entry) -> Result<bool> {
        let to = self.repo.join(&e.path);
        if through_a_link(&self.repo, &e.path) {
            return Ok(false);
        }
        if let Some(old) = &e.old
            && !take(&to, &self.at("old", e), old)?
        {
            return Ok(false);
        }
        if e.new.is_none() {
            prune(&self.repo, &to);
            return Ok(true);
        }
        let from = self.at("new", e);
        if stamp(&from) != e.new {
            return Err(Error::other(format!("{} was changed", from.display())));
        }
        link(&from, &to)
    }

    /// Takes back what [`Self::put_in`] did, however far it got; returns the files that are
    /// somebody else's by now, which are left as they are.
    pub async fn take_back(&self) -> Result<Vec<String>> {
        let mut theirs = Vec::new();
        let added = self.entries.iter().filter(|e| e.old.is_none());
        let rest = self.entries.iter().filter(|e| e.old.is_some());
        for (i, e) in added.chain(rest).enumerate() {
            if i % TURN == 0 {
                tokio::task::yield_now().await;
            }
            if !self.take_one_back(e)? {
                theirs.push(e.path.clone());
            }
        }
        Ok(theirs)
    }

    fn take_one_back(&self, e: &Entry) -> Result<bool> {
        let (at, old) = (self.repo.join(&e.path), self.at("old", e));
        let now = stamp(&at);
        if now == e.old {
            return Ok(true);
        }
        if through_a_link(&self.repo, &e.path) {
            return Ok(false);
        }
        if now.is_some() {
            let Some(new) = e.new.as_ref().filter(|n| now.as_ref() == Some(*n)) else {
                return Ok(false);
            };
            if !take(&at, &self.at("trash", e), new)? {
                return Ok(false);
            }
        }
        if e.old.is_none() {
            prune(&self.repo, &at);
            return Ok(true);
        }
        // Not there: the person deleted it before its turn.
        let kept = stamp(&old);
        Ok(kept.is_some() && link(&old, &at)? && kept == e.old)
    }
}

/// Moves `from` to `to` if it is as `expected`; false, with everything as it was, if not.
fn take(from: &Path, to: &Path, expected: &Stamp) -> Result<bool> {
    if stamp(from).as_ref() != Some(expected) {
        return Ok(false);
    }
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        r => r?,
    }
    // Saved between the look and the move: nobody can come between now.
    if stamp(to).as_ref() == Some(expected) {
        return Ok(true);
    }
    link(to, from)?;
    Ok(false)
}

/// `to` becomes `from` too; false when something is there already.
fn link(from: &Path, to: &Path) -> Result<bool> {
    if let Some(dir) = to.parent() {
        match std::fs::create_dir_all(dir) {
            // A file where the directory has to be.
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::AlreadyExists | ErrorKind::NotADirectory
                ) =>
            {
                return Ok(false);
            }
            r => r?,
        }
    }
    match std::fs::hard_link(from, to) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(false),
        r => r.map(|()| true),
    }
}

/// Removes the directories above `path` that are empty without it, as git does.
pub(super) fn prune(repo: &Path, path: &Path) {
    let mut dir = path.parent();
    while let Some(d) = dir.filter(|d| *d != repo) {
        if std::fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// Git writes no file through a link; one that is found there is not git's.
pub(super) fn through_a_link(repo: &Path, f: &str) -> bool {
    let mut at = repo.to_path_buf();
    let parts: Vec<Component<'_>> = Path::new(f).components().collect();
    parts.iter().take(parts.len().saturating_sub(1)).any(|c| {
        at.push(c);
        std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink())
    })
}

#[cfg(test)]
#[path = "swap_tests.rs"]
mod tests;
