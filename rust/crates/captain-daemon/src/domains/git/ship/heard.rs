//! The last "done" shipping has heard of. A daemon killed in the milliseconds between a task's
//! "done" and its line in `landing-in-flight.json` left a task that looked like one of an older
//! daemon: named on a card, with the delivery left to the person (exploratory C8, 12/23). A task
//! done after this mark is one no daemon got to, so the next one delivers it by itself.

use std::collections::HashMap;

use captain_protocol::CaptainError;
use serde_json::Value;

use super::ShipTrees;
use super::news::news_in;
use super::retry::answered;
use crate::domains::git::integration::finished;
use crate::domains::heard::since;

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
            let mut ids = finished(&since(&self.store, mark, "task")?);
            ids.extend(self.to_retry(&answered(&since(&self.store, mark, "ask")?)));
            for id in ids {
                if !out.done.contains(&id) && !matches!(self.finished_tree(&id), Ok(None)) {
                    self.begun(&id);
                    out.done.push(id);
                }
            }
            out.news = news_in(&since(&self.store, mark, "source")?.0);
        }
        self.keep_news(&out.news);
        self.heard.saved(u64::try_from(head).unwrap_or(0));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::domains::git::ship::landing::tests::Setup;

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
