//! A turn that failed, read in the agent's own log. Codex before 0.177 runs no hook for one, and a
//! newer one does not say which attempt was its last where the person's config sets fewer: such a
//! run read as working for good, and nobody was told (exploratory test 12/25).
//!
//! An agent draws its error on the screen, so a change there is when to look.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use captain_adapters::RawSignal;
use captain_core::RunState;

use super::{Runs, lock};
use crate::domains::report::log_in;

/// The log is written a moment after the screen. A working agent draws all the time: this is also
/// how seldom its log is read.
const LOOK_AFTER: Duration = Duration::from_secs(2);
/// A failed turn is the last thing in the log, and its line is short.
const TAIL: u64 = 16 * 1024;

fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let from = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

impl Runs {
    /// The run's screen changed after start.
    pub(super) fn watch_log(&self, run_id: &str) {
        let key = format!("log:{run_id}");
        if lock(&self.st).probing.contains(&key) || self.log_to_watch(run_id).is_none() {
            return;
        }
        let Some(me) = self.me() else { return };
        lock(&self.st).probing.insert(key.clone());
        let id = run_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(LOOK_AFTER).await;
            // Output from here on has its own look.
            lock(&me.st).probing.remove(&key);
            let Some((dirs, session)) = me.log_to_watch(&id) else {
                return;
            };
            let read = tokio::task::spawn_blocking(move || {
                let path = dirs.iter().find_map(|d| log_in(d, &session))?;
                tail(&path).ok()
            });
            if let Ok(Some(text)) = read.await {
                me.ingest(&id, &RawSignal::Log(text), None);
            }
        });
    }

    /// Where the log of a run at work is, if its agent tells there how a turn ended.
    fn log_to_watch(&self, run_id: &str) -> Option<(Vec<PathBuf>, String)> {
        let run = self.get(run_id).ok()?;
        if run.state != RunState::Working {
            return None;
        }
        let adapter = self.adapter(&run.adapter).ok()?;
        if !adapter.failures_in_log() {
            return None;
        }
        let session = run.session_ref?;
        let dirs = adapter.session_log_dirs(self.rt.config.vars(), &session);
        Some((dirs, session))
    }
}
