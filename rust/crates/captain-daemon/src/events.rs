//! Committed events as the server streams them to subscribers (TECH_DESIGN §9.1): replay from the
//! events table, then live batches from the bus.

use std::sync::{Arc, Mutex};

use captain_protocol::CaptainError;
use serde_json::Value;

use crate::bus::Bus;

/// One committed event, serialised once and shared by every subscriber that gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedEvent {
    pub seq: u64,
    pub entity: String,
    pub entity_id: String,
    /// The wire form (`Event` in the protocol: seq, ts, actor, type, entity, entityId, payload,
    /// cmdId).
    pub json: Arc<Value>,
}

impl PublishedEvent {
    /// From an event's wire JSON; `None` if it lacks seq, entity or entityId.
    #[must_use]
    pub fn from_json(json: Value) -> Option<Self> {
        let seq = json.get("seq")?.as_u64()?;
        let entity = json.get("entity")?.as_str()?.to_owned();
        let entity_id = json.get("entityId")?.as_str()?.to_owned();
        Some(Self {
            seq,
            entity,
            entity_id,
            json: Arc::new(json),
        })
    }

    /// `task` matches every task event, `task:t_…` one task's.
    #[must_use]
    pub fn matches(&self, topic: &str) -> bool {
        match topic.split_once(':') {
            None => self.entity == topic,
            Some((entity, id)) => self.entity == entity && self.entity_id == id,
        }
    }
}

/// A batch core committed, in seq order. Whoever commits publishes it on the [`Bus`].
#[derive(Debug, Clone)]
pub struct Committed(pub Arc<[PublishedEvent]>);

/// Reads the events table for replay. Implemented over captain-core.
pub trait EventLog: Send + Sync {
    /// Events with `seq > since`, oldest first, at most [`PAGE`].
    fn read(&self, since: u64) -> Result<Vec<PublishedEvent>, CaptainError>;
}

pub const PAGE: usize = 1000;

/// An in-memory log that also publishes what is appended: tests, and the runtime until core is
/// plugged in.
#[derive(Debug, Default)]
pub struct MemoryEventLog {
    events: Mutex<Vec<PublishedEvent>>,
}

impl MemoryEventLog {
    /// Append events (seq assigned here) and publish them as one [`Committed`] batch.
    pub fn commit(&self, bus: &Bus, events: impl IntoIterator<Item = (String, String, Value)>) {
        let batch: Vec<PublishedEvent> = {
            let mut all = self
                .events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut out = Vec::new();
            for (entity, entity_id, payload) in events {
                let seq = all.last().map_or(1, |e| e.seq + 1);
                let json = serde_json::json!({
                    "seq": seq,
                    "ts": crate::clock::iso_from_ms(0),
                    "actor": "system",
                    "type": format!("{entity}.updated"),
                    "entity": entity,
                    "entityId": entity_id,
                    "payload": payload,
                    "cmdId": null,
                });
                let e = PublishedEvent {
                    seq,
                    entity,
                    entity_id,
                    json: Arc::new(json),
                };
                all.push(e.clone());
                out.push(e);
            }
            out
        };
        if !batch.is_empty() {
            bus.emit(&Committed(batch.into()));
        }
    }
}

impl EventLog for MemoryEventLog {
    fn read(&self, since: u64) -> Result<Vec<PublishedEvent>, CaptainError> {
        let all = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(all
            .iter()
            .filter(|e| e.seq > since)
            .take(PAGE)
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics() {
        let e = PublishedEvent::from_json(serde_json::json!({
            "seq": 3, "entity": "task", "entityId": "t_1"
        }))
        .unwrap();
        assert!(e.matches("task"));
        assert!(e.matches("task:t_1"));
        assert!(!e.matches("task:t_2"));
        assert!(!e.matches("run"));
    }
}
