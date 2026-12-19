//! The shared browser's history (TECH_DESIGN §20.3): every tab opened, action taken and change of
//! control goes into the event log with its actor. The browser itself is the daemon's; nothing of
//! it is stored here (tabs die with their Chrome).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::sql::object;
use crate::tx::Ctx;
use crate::{CommandOutput, Core, Result};

/// Event types this command may write (protocol `EVENT_TYPES`).
pub const BROWSER_EVENTS: [&str; 5] = [
    "browser.opened",
    "browser.acted",
    "browser.closed",
    "browser.control_changed",
    "browser.hosts_changed",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserRecordParams {
    /// One of [`BROWSER_EVENTS`].
    pub kind: String,
    /// The tree's top-level task: the event's entity.
    pub root_task_id: String,
    pub payload: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserRecorded {
    pub seq: i64,
}

impl Core {
    pub fn browser_record(
        &mut self,
        ctx: &Ctx,
        p: &BrowserRecordParams,
    ) -> Result<CommandOutput<BrowserRecorded>> {
        if !BROWSER_EVENTS.contains(&p.kind.as_str()) {
            return Err(captain_protocol::CaptainError::new(
                captain_protocol::ErrorCode::Internal,
                format!("{} is not a browser event", p.kind),
            ));
        }
        self.command("browser.record", ctx, p, |tx| {
            let seq = tx.emit(
                &p.kind,
                "task",
                &p.root_task_id,
                object(Value::Object(p.payload.clone())),
            )?;
            Ok(BrowserRecorded { seq })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ReadEventsParams;

    #[test]
    fn records_on_the_root_task_with_the_actor() {
        let mut core = Core::open_in_memory().unwrap();
        let ctx = Ctx::new("run:r_1", "2026-12-19T08:00:00.000Z");
        let mut payload = Map::new();
        payload.insert("tabId".into(), Value::String("b_1a2b3c4d".into()));
        let out = core
            .browser_record(
                &ctx,
                &BrowserRecordParams {
                    kind: "browser.opened".into(),
                    root_task_id: "t_0".into(),
                    payload,
                },
            )
            .unwrap();
        assert_eq!(out.events.len(), 1);
        let ev = core
            .read_events(&ReadEventsParams {
                since: 0,
                limit: None,
                actor: None,
                entity: None,
                entity_id: None,
            })
            .unwrap();
        let last = ev.last().unwrap();
        assert_eq!(last.kind, "browser.opened");
        assert_eq!(last.actor, "run:r_1");
        assert_eq!(last.entity_id, "t_0");
        assert!(
            core.browser_record(
                &ctx,
                &BrowserRecordParams {
                    kind: "task.created".into(),
                    root_task_id: "t_0".into(),
                    payload: Map::new()
                }
            )
            .is_err()
        );
    }
}
