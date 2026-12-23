//! What a listener has dealt with, as a mark in the event log. The bus says each event once, and a
//! daemon that stops between an event and what it asks for forgets the event. What comes after the
//! mark no daemon got to, so the next one reads it again.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::ReadEventsParams;
use captain_protocol::CaptainError;

use crate::domains::verify::in_flight::InFlightFile;
use crate::events::{Committed, PublishedEvent};
use crate::store::Store;

const KEY: &str = "done";
const PAGE: i64 = 1000;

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
