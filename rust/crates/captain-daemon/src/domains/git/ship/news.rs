//! News about a finished task's PR that a stopped daemon had not dealt with (exploratory C11,
//! 12/23). A source says each thing once: a daemon killed between that and mending the PR left it
//! broken, with no agent on it and no card. So the news is in `pr-news.json` from before anyone
//! works on it until it is dealt with, and the next daemon goes on from there.

use std::collections::HashMap;
use std::iter::repeat;
use std::path::Path;
use std::sync::Arc;

use captain_core::{RunListParams, RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::offline::{BEHIND_THE_CARD, PAUSES};
use super::outgrown::{BACK_NOTE, MERGED_NOTE, NEEDS_YOU, Trouble, agent_note, is_trouble};
use super::{ShipTrees, is_offline};
use crate::domains::git::send_back::SendBack;
use crate::domains::subscriptions::service::Observed;
use crate::events::PublishedEvent;
use crate::runtime::Phase;

/// What of a batch is news for shipping, by a key of its own.
pub(super) fn news_in(batch: &[PublishedEvent]) -> HashMap<String, Value> {
    batch
        .iter()
        .filter(|e| {
            Observed::of_event(&e.json)
                .is_some_and(|o| is_trouble(&o.change.kind) || o.change.kind == "pr.merged")
        })
        .map(|e| (e.seq.to_string(), (*e.json).clone()))
        .collect()
}

fn is_away(out: &Result<(), CaptainError>) -> bool {
    out.as_ref().is_err_and(|e| is_offline(&e.body.message))
}

impl ShipTrees {
    pub(super) fn keep_news(&self, news: &HashMap<String, Value>) {
        self.news.update(|m| m.extend(news.clone()));
    }

    /// Each on its own: mending one PR can take minutes.
    pub(super) fn act_on_news(self: &Arc<Self>, news: HashMap<String, Value>) {
        for (key, event) in news {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                let Some(o) = Observed::of_event(&event) else {
                    return me.news.forget(&key);
                };
                let out = if is_trouble(&o.change.kind) {
                    me.on_trouble(&o).await
                } else {
                    me.on_merged(&o).await
                };
                me.dealt_with(&key, &event, &o, out);
            });
        }
    }

    /// What the last daemon left, oldest first.
    pub(super) async fn finish_news(self: Arc<Self>, left: HashMap<String, Value>) {
        let mut left: Vec<(String, Value)> = left.into_iter().collect();
        left.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
        if left.is_empty() {
            return;
        }
        // Agents start only then.
        let mut phase = self.rt.watch_phase();
        let _ = phase.wait_for(|p| *p != Phase::Starting).await;
        for (key, event) in left {
            let Some(o) = Observed::of_event(&event) else {
                self.news.forget(&key);
                continue;
            };
            tracing::info!(
                pr = o.item_key,
                kind = o.change.kind,
                "going on with news of a PR"
            );
            let since = event.get("ts").and_then(Value::as_str).unwrap_or_default();
            let out = self.go_on(&o, since).await;
            self.dealt_with(&key, &event, &o, out);
        }
    }

    async fn go_on(&self, o: &Observed, since: &str) -> Result<(), CaptainError> {
        match Trouble::of(&o.change.kind) {
            Some(trouble) => self.go_on_mending(trouble, o, since).await,
            None => self.on_merged(o).await,
        }
    }

    /// A merge heard of while the network was away was forgotten: the PRs above it stayed as they
    /// were, and work that needed another PR got none (random test, 12/24).
    /// CI that failed meanwhile was a card about the network. After half an hour it is one.
    async fn go_on_later(self: Arc<Self>, key: String, event: Value) {
        let Some(o) = Observed::of_event(&event) else {
            return self.news.forget(&key);
        };
        let since = event.get("ts").and_then(Value::as_str).unwrap_or_default();
        for (n, pause) in (1..).zip(PAUSES.into_iter().chain(repeat(BEHIND_THE_CARD))) {
            tokio::select! {
                () = self.rt.shutdown.cancelled() => return,
                () = tokio::time::sleep(pause) => {}
            }
            let mut out = self.go_on(&o, since).await;
            if let Err(e) = &out
                && n >= PAUSES.len()
                && is_trouble(&o.change.kind)
                && !self.push_waits(&o)
            {
                out = self.not_mended(&o, e);
            }
            if !is_away(&out) {
                return self.dealt_with(&key, &event, &o, out);
            }
        }
    }

    /// That has a card of its own by then (`offline.rs`).
    fn push_waits(&self, o: &Observed) -> bool {
        let head = o.change.data.get("headRef").and_then(Value::as_str);
        let task = self.task_of(head).ok().flatten();
        task.is_some_and(|id| self.waits.is_waiting(&id))
    }

    fn dealt_with(
        self: &Arc<Self>,
        key: &str,
        event: &Value,
        o: &Observed,
        out: Result<(), CaptainError>,
    ) {
        if is_away(&out) {
            tracing::info!(pr = o.item_key, "news of a PR waits for the network");
            let later = Arc::clone(self).go_on_later(key.to_owned(), event.clone());
            tokio::spawn(later);
            return;
        }
        if let Err(e) = out {
            tracing::error!(pr = o.item_key, error = %e, "nobody dealt with news of a finished task's PR");
        }
        // A stopping daemon is refused git, its store and agents: the next one tries again.
        if !self.rt.shutdown.is_cancelled() {
            self.news.forget(key);
        }
    }

    async fn go_on_mending(
        &self,
        trouble: Trouble,
        o: &Observed,
        since: &str,
    ) -> Result<(), CaptainError> {
        let head = o.change.data.get("headRef").and_then(Value::as_str);
        let Some(id) = self.task_of(head)? else {
            return Ok(());
        };
        let Ok(got) = self.store.query(|c| c.task_get(&id)) else {
            return Ok(()); // Another home's task.
        };
        let task = got.task.task;
        let notes = self.notes_since(&id, since)?;
        let mended = trouble == Trouble::Conflict;
        if notes
            .iter()
            .any(|(_, n)| n.starts_with(NEEDS_YOU) || (mended && n.starts_with(MERGED_NOTE)))
        {
            return Ok(());
        }
        let mark = format!("{BACK_NOTE} {}: ", trouble.word());
        let Some((at, what)) = notes.iter().rev().find_map(|(at, n)| {
            let (what, _) = n.strip_prefix(&mark)?.split_once("; sent back")?;
            Some((at, what))
        }) else {
            return self.on_trouble(o).await;
        };
        // It is noted before the task opens again and its agent starts.
        if task.archived_at.is_some()
            || task.intent == TaskIntent::Cancelled
            || self.agent_since(&task, at)?
        {
            return Ok(());
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&id))? else {
            return Ok(());
        };
        let Some(base) = self.pr_base(&task, Path::new(&rec.repo)).await? else {
            return Ok(());
        };
        let back = SendBack {
            rt: &self.rt,
            store: &self.store,
            stop_wait: super::landing::STOP_WAIT,
        };
        let remote = self.worktrees.remote_name(Path::new(&rec.repo)).await;
        let at = (remote.as_str(), base.as_str());
        let note = agent_note(&task, back.role(&task)?, trouble, at, what, o);
        back.again(&task, &note).await.map(|_| ())
    }

    /// When and what was noted on the task from `since` on, oldest first.
    fn notes_since(&self, id: &str, since: &str) -> Result<Vec<(String, String)>, CaptainError> {
        let past = self.store.query(|c| c.task_past(id))?;
        Ok(past
            .into_iter()
            .filter(|i| i.kind == "task.logged" && i.ts.as_str() >= since)
            .filter_map(|i| Some((i.ts, i.text.strip_prefix("note: ")?.to_owned())))
            .collect())
    }

    fn agent_since(&self, task: &Task, at: &str) -> Result<bool, CaptainError> {
        let runs = self.store.query(|c| {
            c.run_list(&RunListParams {
                task_id: Some(task.id.clone()),
                limit: Some(50),
                ..RunListParams::default()
            })
        })?;
        Ok(runs
            .items
            .iter()
            .any(|r| r.role != RunRole::Verifier && r.created_at.as_str() >= at))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domains::git::ship::landing::tests::Setup;

    fn observed(seq: u64, kind: &str) -> PublishedEvent {
        PublishedEvent::from_json(json!({
            "id": format!("e{seq}"), "seq": seq, "ts": "2026-12-23T09:00:00.000Z",
            "actor": "system", "entity": "source", "entityId": "s1", "type": "source.observed",
            "payload": { "source": "gh", "itemKey": "acme/app#1", "change": {
                "kind": kind, "observationKey": "k", "summary": "s",
                "data": { "headRef": "someone/elses" },
            }},
        }))
        .unwrap()
    }

    #[test]
    fn trouble_and_merges_are_news() {
        let kinds = ["pr.conflict", "pr.commented", "pr.ci_failed", "pr.merged"];
        let batch: Vec<_> = (1..).zip(kinds).map(|(i, k)| observed(i, k)).collect();
        let mut got: Vec<String> = news_in(&batch).into_keys().collect();
        got.sort();
        assert_eq!(got, ["1", "3", "4"]);
    }

    #[tokio::test]
    async fn a_stopping_daemon_leaves_the_news_to_the_next() {
        let s = Setup::new();
        std::fs::create_dir_all(&s.home).unwrap();
        let news = news_in(&[observed(7, "pr.ci_failed")]);
        s.ship.keep_news(&news);
        let o = Observed::of_event(&news["7"]).unwrap();
        s.ship.rt.shutdown.cancel();
        s.ship.dealt_with("7", &news["7"], &o, Ok(()));
        let next = s.next_daemon();
        assert_eq!(next.news.load(), news);
        next.news.forget("7");
        assert!(s.next_daemon().news.load().is_empty());
    }
}
