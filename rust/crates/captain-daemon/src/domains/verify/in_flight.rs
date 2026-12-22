//! Verifications under way, on disk (`verify-in-flight.json`), so that a daemon stop between a
//! verdict and its judgement does not leave the task in verify for good (#245). Who is on the panel
//! and what the worktree looked like lived only in memory; verdicts themselves are in the DB.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// One verification as the next daemon needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    /// The panel it belongs to in this daemon (0 while the verify commands run). Only lets a late
    /// write of an old panel leave a newer one alone; meaningless after a restart.
    #[serde(default)]
    pub panel: u64,
    /// The models to verify with again, if it has to start over.
    #[serde(default)]
    pub models: Vec<String>,
    /// The verifiers started so far.
    #[serde(default)]
    pub runs: Vec<String>,
    /// The worktree's state when they started (see `Worktrees::state_of`). For a landing: the
    /// commits it moves the default branch from and to (`git/ship/unfinished.rs`).
    #[serde(default)]
    pub before: Option<String>,
    /// The event log's head when the task was handed over: a status change after it withdraws the
    /// check. None in a file an older daemon wrote.
    #[serde(default)]
    pub since: Option<i64>,
    /// The event log's head when the panel was put together: a verdict after it is the panel's,
    /// also from a verifier that answered before it could be added to `runs`.
    #[serde(default)]
    pub seq: Option<i64>,
    /// Who asked for it, for a plan check (`plans/check/restart.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// The event log's head when the verifiers' brief was written: criteria changed after it need
    /// another check. None before there is a brief, and in a file an older daemon wrote.
    #[serde(default)]
    pub worded: Option<i64>,
}

#[derive(Debug)]
pub struct InFlightFile<T = Saved> {
    path: PathBuf,
    /// Writes in the order the map changed: two writers must not swap snapshots.
    map: Mutex<HashMap<String, T>>,
}

impl InFlightFile {
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self::named(home, "verify-in-flight.json")
    }

    /// Forget a task's verification, unless a newer panel has taken its place.
    pub fn done(&self, task_id: &str, panel: u64) {
        self.update(|m| {
            if m.get(task_id).is_some_and(|s| s.panel == panel) {
                m.remove(task_id);
            }
        });
    }

    pub fn add_run(&self, task_id: &str, panel: u64, run_id: &str) {
        self.update(|m| {
            if let Some(s) = m.get_mut(task_id).filter(|s| s.panel == panel) {
                s.runs.push(run_id.to_owned());
            }
        });
    }
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned> InFlightFile<T> {
    /// The same for other work a restart must finish (`git/ship/landing.rs`, `trials/picking.rs`).
    #[must_use]
    pub fn named(home: &Path, file: &str) -> Self {
        Self {
            path: home.join(file),
            map: Mutex::new(HashMap::new()),
        }
    }

    /// What the last daemon left; becomes this daemon's starting state.
    pub fn load(&self) -> HashMap<String, T> {
        let read = std::fs::read(&self.path).ok().and_then(|b| {
            serde_json::from_slice::<HashMap<String, T>>(&b)
                .inspect_err(|e| {
                    tracing::warn!(file = %self.path.display(), error = %e, "in-flight file unreadable; ignored");
                })
                .ok()
        });
        let loaded = read.unwrap_or_default();
        loaded.clone_into(&mut self.map.lock().unwrap_or_else(PoisonError::into_inner));
        loaded
    }

    /// Change one task's entry and write the whole file.
    pub fn update(&self, f: impl FnOnce(&mut HashMap<String, T>)) {
        let mut map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        let before = map.clone();
        f(&mut map);
        if *map == before {
            return;
        }
        if let Err(e) = write_private(&self.path, &map) {
            // The work itself goes on; only a restart in the middle of it is not covered.
            tracing::warn!(file = %self.path.display(), error = %e, "could not save work in flight");
        }
    }

    pub fn get(&self, task_id: &str) -> Option<T> {
        let map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        map.get(task_id).cloned()
    }

    pub fn set(&self, task_id: &str, saved: T) {
        self.update(|m| {
            m.insert(task_id.to_owned(), saved);
        });
    }

    pub fn forget(&self, task_id: &str) {
        self.update(|m| {
            m.remove(task_id);
        });
    }
}

fn write_private<T: Serialize>(path: &Path, map: &HashMap<String, T>) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if map.is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut body = serde_json::to_vec(map).map_err(std::io::Error::other)?;
    body.push(b'\n');
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(&body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_restart_and_an_old_panel_does_not_clear_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let f = InFlightFile::new(dir.path());
        f.set(
            "t1",
            Saved {
                panel: 3,
                models: vec!["haiku".into()],
                runs: vec![],
                before: Some("abc".into()),
                since: Some(7),
                seq: Some(8),
                by: None,
                worded: Some(8),
            },
        );
        f.add_run("t1", 3, "r_1");
        f.add_run("t1", 2, "r_old");
        f.done("t1", 2);

        let next = InFlightFile::new(dir.path());
        let got = next.load();
        assert_eq!(got["t1"].runs, vec!["r_1".to_owned()]);
        assert_eq!(got["t1"].before.as_deref(), Some("abc"));

        next.done("t1", 3);
        assert!(!dir.path().join("verify-in-flight.json").exists());
        assert!(InFlightFile::new(dir.path()).load().is_empty());
    }

    #[test]
    fn a_damaged_file_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("verify-in-flight.json"), "{nope").unwrap();
        assert!(InFlightFile::new(dir.path()).load().is_empty());
    }
}
