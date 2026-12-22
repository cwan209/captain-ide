//! News survives a restart: what was routed but not sent is on disk (`outbox.rs`), and what was
//! recorded but not routed is read back from the event log.

use std::collections::HashSet;

use captain_core::Watch;
use captain_protocol::CaptainError;
use serde_json::Value;

use super::{Observed, Subscriptions};

/// One subscription's reaction to one change, as its `subscription.fired` event names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fired {
    subscription_id: String,
    item_key: String,
    observation_key: String,
}

impl Fired {
    pub(super) fn new(sub: &Watch, o: &Observed) -> Self {
        Self {
            subscription_id: sub.id.clone(),
            item_key: o.item_key.clone(),
            observation_key: o.change.observation_key.clone(),
        }
    }

    fn of_event(e: &captain_core::Event) -> Option<Self> {
        let text = |k: &str| e.payload.get(k).and_then(Value::as_str).map(str::to_owned);
        (e.kind == "subscription.fired").then_some(())?;
        Some(Self {
            subscription_id: e.entity_id.clone(),
            item_key: text("itemKey")?,
            observation_key: text("observationKey")?,
        })
    }
}

/// Changes a daemon recorded and stopped before routing them.
#[derive(Debug, Default)]
pub struct Unrouted {
    /// One per commit: the seq of its last change, and its changes.
    pub batches: Vec<(i64, Vec<Observed>)>,
    /// What it had done about some of them already.
    pub fired: HashSet<Fired>,
}

impl Subscriptions {
    /// One line for a run, kept on disk until it has been sent.
    pub(super) fn tell(&self, run_id: &str, line: &str, urgent: bool) {
        self.outbox.add(run_id, line);
        self.coalescer.add(run_id, line, urgent);
    }

    /// Whether the changes of the commit that ended at `seq` have been routed.
    pub fn is_routed(&self, seq: i64) -> bool {
        self.outbox.routed().is_some_and(|done| seq <= done)
    }

    pub fn set_routed(&self, seq: i64) {
        self.outbox.set_routed(seq);
    }

    /// Before anything can be committed: where routing begins. A first start has no history to catch
    /// up on, nor has a database restored from an older backup.
    pub fn begin(&self) -> Result<(), CaptainError> {
        let last = self.store.query(captain_core::Core::last_seq)?;
        if self.outbox.routed().is_none_or(|done| done > last) {
            self.outbox.set_routed(last);
        }
        Ok(())
    }

    /// At start: what the last daemon still owed its agents is due again, and the changes it had
    /// recorded but not routed are returned.
    pub fn take_over(&self) -> Result<Unrouted, CaptainError> {
        for (run_id, lines) in self.outbox.waiting() {
            for line in lines {
                self.coalescer.add(&run_id, &line, false);
            }
        }
        let since = self.outbox.routed().unwrap_or(i64::MAX);
        let mut batches: Vec<(i64, Vec<Observed>)> = Vec::new();
        let mut at = String::new();
        for e in self.events_since(since, "source")? {
            let Some(o) = serde_json::to_value(&e)
                .ok()
                .as_ref()
                .and_then(Observed::of_event)
            else {
                continue;
            };
            match batches.last_mut() {
                // One commit has one time.
                Some((seq, batch)) if at == e.ts => {
                    *seq = e.seq;
                    batch.push(o);
                }
                _ => batches.push((e.seq, vec![o])),
            }
            at = e.ts;
        }
        if batches.is_empty() {
            return Ok(Unrouted::default());
        }
        let fired = self.events_since(since, "subscription")?;
        Ok(Unrouted {
            batches,
            fired: fired.iter().filter_map(Fired::of_event).collect(),
        })
    }

    fn events_since(
        &self,
        since: i64,
        entity: &str,
    ) -> Result<Vec<captain_core::Event>, CaptainError> {
        let p = captain_core::ReadEventsParams {
            since,
            limit: Some(i64::MAX),
            entity: Some(entity.to_owned()),
            ..captain_core::ReadEventsParams::default()
        };
        self.store.query(|c| c.read_events(&p))
    }
}
