//! What a listener has dealt with, as a mark in the event log. The bus says each event once, and a
//! daemon that stops between an event and what it asks for forgets the event. What comes after the
//! mark no daemon got to, so the next one reads it again.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::{ReadEventsParams, RunState};
use captain_protocol::CaptainError;

use crate::domains::verify::in_flight::InFlightFile;
use crate::events::{Committed, PublishedEvent};
use crate::runtime::{Phase, Runtime};
use crate::store::Store;

const KEY: &str = "done";
const PAGE: i64 = 1000;
const RESUME_POLL: Duration = Duration::from_millis(250);
/// A minute: an agent that is not up by then may never be.
const RESUME_POLLS: u32 = 240;

#[derive(Debug)]
pub struct Heard {
    file: InFlightFile<u64>,
    /// The last daemon's mark.
    pub before: Option<u64>,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    newest: u64,
    /// Heard of, but not dealt with yet: the mark stays before them.
    open: BTreeSet<u64>,
}

impl Heard {
    #[must_use]
    pub fn named(home: &Path, file: &str) -> Self {
        let file = InFlightFile::named(home, file);
        Self {
            before: file.load().get(KEY).copied(),
            file,
            state: Mutex::default(),
        }
    }

    /// Before anything is done about a batch that ends with event `seq`.
    pub fn begin(&self, seq: u64) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.open.insert(seq);
    }

    /// What the batch that ends with `seq` asks for is done, or saved elsewhere.
    pub fn saved(&self, seq: u64) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.open.remove(&seq);
        s.newest = s.newest.max(seq);
        let mark = s
            .open
            .first()
            .map_or(s.newest, |first| s.newest.min(first.saturating_sub(1)));
        // Under the lock: two writers must not swap their marks.
        self.file.set(KEY, mark);
    }
}

/// Waits until the agents of before the restart are up: they start one after another, and one that
/// still waits is nobody's agent yet. False when none come back (safe mode, or the daemon stops):
/// what was not heard is then the next daemon's.
pub async fn agents_are_back(rt: &Runtime, store: &Store) -> bool {
    let mut phase = rt.watch_phase();
    let _ = phase.wait_for(|p| *p != Phase::Starting).await;
    for _ in 0..RESUME_POLLS {
        if rt.phase() != Phase::Ready {
            return false;
        }
        let waiting = store.query(|c| {
            let runs = c.runs_active()?;
            Ok(runs
                .iter()
                .any(|r| r.run.state == RunState::Queued && r.run.resumed_from.is_some()))
        });
        if !waiting.unwrap_or(false) {
            break;
        }
        tokio::time::sleep(RESUME_POLL).await;
    }
    true
}

/// The events of one kind of thing after `mark`.
pub fn since(store: &Store, mark: u64, entity: &str) -> Result<Committed, CaptainError> {
    let mut since = i64::try_from(mark).unwrap_or(i64::MAX);
    let mut all: Vec<PublishedEvent> = Vec::new();
    loop {
        let page = store.query(|c| {
            c.read_events(&ReadEventsParams {
                since,
                limit: Some(PAGE),
                entity: Some(entity.to_owned()),
                ..ReadEventsParams::default()
            })
        })?;
        let Some(last) = page.last().map(|e| e.seq) else {
            return Ok(Committed(Arc::from(all)));
        };
        since = last;
        all.extend(
            page.iter()
                .filter_map(|e| serde_json::to_value(e).ok())
                .filter_map(PublishedEvent::from_json),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(home: &Path) -> Option<u64> {
        Heard::named(home, "x.json").before
    }

    #[test]
    fn the_mark_stays_before_what_is_not_saved_yet() {
        let dir = tempfile::tempdir().unwrap();
        let h = Heard::named(dir.path(), "x.json");
        assert_eq!(mark(dir.path()), None);
        h.begin(5);
        h.begin(9);
        h.saved(9);
        assert_eq!(mark(dir.path()), Some(4));
        h.saved(5);
        assert_eq!(mark(dir.path()), Some(9));
    }
}
