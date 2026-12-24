//! The PRs that wait for the person stand in one chat message that is sent anew when something in it
//! changes, in place of the last one. While somebody merged four stacked PRs one by one, twelve
//! messages came in twelve minutes, "do not merge #8 yet" three times (real Claude, 12/24).

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::{CaptainMessage, CaptainMessageKind, Origin};
use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::Captain;
use crate::domains::captain::chat::ChatRow;

/// Starts the history row that names a list and the one it replaces, `-` for none:
/// `pr-list <new> <old>`. The desktop hides the old one (`views/captain/chat.rs`).
const PR_LIST: &str = "pr-list ";

/// How many rows back the last list is looked for. Every command Quoll ran is a row too, so an
/// afternoon is well over a thousand.
const LOOK_BACK: i64 = 5000;

/// The list that stands in the chat now.
fn standing(items: &[CaptainMessage]) -> Option<&CaptainMessage> {
    let id = items
        .iter()
        .rev()
        .filter(|m| m.kind == CaptainMessageKind::Event)
        .find_map(|m| m.body.strip_prefix(PR_LIST)?.split(' ').next())?;
    items.iter().find(|m| m.id == id)
}

impl Captain {
    /// `capi captain say --pr-list`. The same words again are no news: nothing moves in the chat.
    pub fn say_pr_list(&self, caller_run: &str, text: &str) -> Result<Value, CaptainError> {
        let page = self.store.query(|c| {
            c.captain_history(&CaptainHistoryParams {
                limit: Some(LOOK_BACK),
                cursor: None,
            })
        })?;
        let last = standing(&page.items);
        if let Some(same) = last.filter(|m| m.body.trim() == text.trim()) {
            return Ok(json!({ "message": same }));
        }
        let said = self.say(caller_run, text)?;
        let of = |key: &str| said["message"][key].as_str().unwrap_or_default().to_owned();
        self.record_logged(
            caller_run,
            &ChatRow {
                turn_id: of("turnId"),
                origin: Origin::CaptainSay,
                kind: CaptainMessageKind::Event,
                body: format!(
                    "{PR_LIST}{} {}",
                    of("id"),
                    last.map_or("-", |m| m.id.as_str())
                ),
                ok: None,
            },
        );
        Ok(said)
    }
}
