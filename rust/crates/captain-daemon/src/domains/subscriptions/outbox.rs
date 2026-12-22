//! What the subscriptions still owe an agent, on disk (`source-news.json`): a change is reported by
//! its source once, so news that only waited in memory for its message (a minute by default, five
//! when the agent was just woken) was lost with a daemon restart.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    /// Every `source.observed` event up to this seq has been routed. None before the first start.
    #[serde(default)]
    routed: Option<i64>,
    /// Run id → lines it has not been sent yet.
    #[serde(default)]
    waiting: BTreeMap<String, Vec<String>>,
}

#[derive(Debug)]
pub struct Outbox {
    path: PathBuf,
    state: Mutex<State>,
}

impl Outbox {
    /// With what the last daemon left.
    #[must_use]
    pub fn open(home: &Path) -> Self {
        let path = home.join("source-news.json");
        let state = std::fs::read(&path).ok().and_then(|b| {
            serde_json::from_slice(&b)
                .inspect_err(|e| {
                    tracing::warn!(file = %path.display(), error = %e, "undelivered news unreadable; ignored");
                })
                .ok()
        });
        Self {
            path,
            state: Mutex::new(state.unwrap_or_default()),
        }
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let before = st.clone();
        f(&mut st);
        if *st == before {
            return;
        }
        if let Err(e) = write_private(&self.path, &st) {
            // The news still goes out; only a restart before that is not covered.
            tracing::warn!(file = %self.path.display(), error = %e, "could not save undelivered news");
        }
    }

    pub fn add(&self, run_id: &str, line: &str) {
        self.update(|s| {
            let lines = s.waiting.entry(run_id.to_owned()).or_default();
            if !lines.iter().any(|l| l == line) {
                lines.push(line.to_owned());
            }
        });
    }

    /// These lines reached the run, or whoever stands in for it.
    pub fn sent(&self, run_id: &str, sent: &[String]) {
        self.update(|s| {
            if let Some(lines) = s.waiting.get_mut(run_id) {
                lines.retain(|l| !sent.contains(l));
                if lines.is_empty() {
                    s.waiting.remove(run_id);
                }
            }
        });
    }

    pub fn waiting(&self) -> BTreeMap<String, Vec<String>> {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.waiting.clone()
    }

    pub fn routed(&self) -> Option<i64> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .routed
    }

    pub fn set_routed(&self, seq: i64) {
        self.update(|s| s.routed = Some(seq));
    }
}

fn write_private(path: &Path, state: &State) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let tmp = path.with_extension("json.tmp");
    let mut body = serde_json::to_vec(state).map_err(std::io::Error::other)?;
    body.push(b'\n');
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(&body)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_not_sent_across_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let a = Outbox::open(dir.path());
        assert_eq!(a.routed(), None);
        a.add("r1", "one");
        a.add("r1", "one");
        a.add("r1", "two");
        a.add("r2", "three");
        a.set_routed(7);
        a.sent("r1", &["one".into()]);
        a.sent("r2", &["three".into()]);

        let b = Outbox::open(dir.path());
        assert_eq!(b.routed(), Some(7));
        let left: Vec<_> = b.waiting().into_iter().collect();
        assert_eq!(left, [("r1".to_owned(), vec!["two".to_owned()])]);

        std::fs::write(dir.path().join("source-news.json"), "{nope").unwrap();
        assert!(Outbox::open(dir.path()).waiting().is_empty());
    }
}
