//! The last "done" shipping has heard of. A daemon killed in the milliseconds between a task's
//! "done" and its line in `landing-in-flight.json` left a task that looked like one of an older
//! daemon: named on a card, with the delivery left to the person (exploratory C8, 12/23). A task
//! done after this mark is one no daemon got to, so the next one delivers it by itself.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use captain_core::ReadEventsParams;
use captain_protocol::CaptainError;
use serde_json::Value;

use super::ShipTrees;
use super::news::news_in;
use super::retry::answered;
use crate::domains::git::integration::finished;
use crate::domains::verify::in_flight::InFlightFile;
use crate::events::{Committed, PublishedEvent};

const KEY: &str = "done";
const PAGE: i64 = 1000;

#[derive(Debug)]
pub(super) struct Heard {
    file: InFlightFile<u64>,
    /// The last daemon's mark.
    before: Option<u64>,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    newest: u64,
    /// Heard of, but not saved as work to finish yet: the mark stays before them.
    open: BTreeSet<u64>,
}

impl Heard {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "done-heard.json");
        Self {
            before: file.load().get(KEY).copied(),
            file,
            state: Mutex::default(),
        }
    }

    /// Before anything is done about a batch that ends with event `seq`.
    pub(super) fn begin(&self, seq: u64) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.open.insert(seq);
    }

    /// Everything up to `seq` that has to go out is saved.
    pub(super) fn saved(&self, seq: u64) {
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

/// What was committed after the mark.
#[derive(Debug, Default)]
pub(super) struct Unheard {
    pub done: Vec<String>,
    pub news: HashMap<String, Value>,
}

impl ShipTrees {
    /// Tasks that became done or that the person said to deliver, and news of PRs, without the last daemon noting it. None at the first
    /// start with this mark: nobody knows what the person has done since about those before it.
    pub(super) fn unheard(&self) -> Result<Unheard, CaptainError> {
        let head = self.store.query(captain_core::Core::last_seq)?;
        let mut out = Unheard::default();
        if let Some(mark) = self.heard.before {
            let mut ids = finished(&self.since(mark, "task")?);
            ids.extend(self.to_retry(&answered(&self.since(mark, "ask")?)));
            for id in ids {
                if !out.done.contains(&id) && !matches!(self.finished_tree(&id), Ok(None)) {
                    self.begun(&id);
                    out.done.push(id);
                }
            }
            out.news = news_in(&self.since(mark, "source")?.0);
        }
        self.keep_news(&out.news);
        self.heard.saved(u64::try_from(head).unwrap_or(0));
        Ok(out)
    }

    /// The events of one kind of thing after `mark`.
    fn since(&self, mark: u64, entity: &str) -> Result<Committed, CaptainError> {
        let mut since = i64::try_from(mark).unwrap_or(i64::MAX);
        let mut all: Vec<PublishedEvent> = Vec::new();
        loop {
            let page = self.store.query(|c| {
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
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::domains::git::ship::landing::tests::Setup;

    fn mark(home: &Path) -> Option<u64> {
        Heard::new(home).before
    }

    #[test]
    fn the_mark_stays_before_what_is_not_saved_yet() {
        let dir = tempfile::tempdir().unwrap();
        let h = Heard::new(dir.path());
        assert_eq!(mark(dir.path()), None);
        h.begin(5);
        h.begin(9);
        h.saved(9);
        assert_eq!(mark(dir.path()), Some(4));
        h.saved(5);
        assert_eq!(mark(dir.path()), Some(9));
    }

    #[tokio::test]
    async fn a_task_done_as_the_daemon_died_is_delivered_by_the_next() {
        let s = Setup::new();
        let old = s.work("old", "old.txt", "o\n").await;
        s.passed(&old);
        // The first daemon with the mark leaves what was done before it to the card.
        assert!(s.ship.unheard().unwrap().done.is_empty());
        let a = s.work("a", "a.txt", "a\n").await;
        s.passed(&a);

        let next = s.next_daemon();
        assert_eq!(next.unheard().unwrap().done, vec![a.id.clone()]);
        Arc::clone(&next)
            .finish_shipping([a.id.clone()].into(), Vec::new())
            .await;
        assert_eq!(s.on_main("a.txt"), "a");
        assert!(s.asks().is_empty(), "{:?}", s.asks());
        assert!(s.next_daemon().unheard().unwrap().done.is_empty());
    }
}
