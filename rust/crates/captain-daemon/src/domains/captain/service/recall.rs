//! `captain.recall` (1.37): the person takes back their newest message Captain has not answered.
//! What Captain never read is `withdrawn`; once it has put anything out, stopping its turn is all
//! that is left, and the result says `stopped` so nobody takes that for undone.

use captain_adapters::InputState;
pub(super) use captain_adapters::claude_code::recall::same_message;
use captain_core::{
    AgentStatus, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Run, RunState,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::{Captain, ChatRow, Mode, write_seen};
use crate::run_control::{SendOutcome, StopOptions};

/// Starts the history row that says what became of a message: `recalled <id> <outcome>`.
pub const RECALLED: &str = "recalled ";

fn conflict(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

/// Whether the person took message `id` back.
pub(super) fn is_recalled(items: &[CaptainMessage], id: &str) -> bool {
    items.iter().any(|m| {
        m.kind == CaptainMessageKind::Event
            && m.body
                .strip_prefix(RECALLED)
                .and_then(|r| r.split(' ').next())
                == Some(id)
    })
}

/// The person's newest message that was not taken back yet.
fn newest(items: &[CaptainMessage]) -> Option<&CaptainMessage> {
    items.iter().rev().find(|m| {
        m.origin == Origin::User
            && m.kind == CaptainMessageKind::UserText
            && !is_recalled(items, &m.id)
    })
}

impl Captain {
    pub async fn recall(&self, meant: Option<&str>) -> Result<Value, CaptainError> {
        let _g = self.serial.lock().await;
        let live = self
            .live()
            .ok_or_else(|| conflict("Quoll is not running: there is nothing to take back"))?;
        if self.mode() == Mode::Headless {
            return Err(conflict(
                "a message to a headless Quoll cannot be taken back",
            ));
        }
        if live.state == RunState::Queued {
            return Err(conflict(
                "Quoll has not started: it waits for you to trust its folder",
            ));
        }
        let page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(200),
        })?;
        if let Some(wire) = self.runs.unqueue_newest(&live.id, meant)? {
            let turn = self.lock().chat.take_back(&wire);
            let row = turn.and_then(|t| {
                page.items
                    .iter()
                    .rev()
                    .find(|m| m.turn_id == t && m.kind == CaptainMessageKind::UserText)
            });
            return Ok(self.recalled(&live, row, &wire, true).await);
        }
        let row = newest(&page.items)
            .filter(|m| m.run_id == live.id)
            .ok_or_else(|| conflict("there is no message to take back"))?;
        let text = row.body.as_str();
        if meant.is_some_and(|m| !same_message(text, m) && !same_message(m, text)) {
            return Err(conflict(
                "this message has not reached Quoll yet: try again",
            ));
        }
        // The message Captain is starting with: Claude has no session yet that could have read it.
        let opening = same_message(&self.lock().launch_brief, text);
        if opening && !self.lock().session_up {
            self.abandon(&live).await;
            return Ok(self.recalled(&live, Some(row), text, true).await);
        }
        let mut state = self.runs.input_state(&live, text).await?;
        if state == InputState::Queued {
            if let Some(others) = self.runs.pull_queued(&live, text).await? {
                let done = self.recalled(&live, Some(row), text, true).await;
                self.send_again(&live, others).await;
                return Ok(done);
            }
            state = self.runs.input_state(&live, text).await?;
        }
        let InputState::Working { first } = state else {
            return Err(conflict("Quoll has already answered this message"));
        };
        // A message that waited in Claude's queue gets a turn no hook announces: the run still
        // reads idle, and only Claude's own status says it works.
        let now = self.runs.get(&live.id)?;
        if now.state != RunState::Working && now.agent_status != Some(AgentStatus::Working) {
            return Err(conflict("Quoll is not working on this message now"));
        }
        let unread = self.runs.stop_turn(&live).await?;
        // A new session's first message carries the checkpoint in front of it. Dropped together,
        // the session would go on without it: the next message starts a new one instead.
        if unread && first && opening && live.resumed_from.is_none() {
            self.abandon(&live).await;
        }
        Ok(self.recalled(&live, Some(row), text, unread).await)
    }

    /// Ends a session that has read nothing worth keeping.
    async fn abandon(&self, live: &Run) {
        let starting = {
            let mut st = self.lock();
            st.switching = true;
            st.switched_out.insert(live.id.clone());
            st.chat.reset();
            !st.session_up
        };
        // A starting Claude takes seconds to hear a polite exit, and has nothing to save.
        let opts = StopOptions {
            force: starting,
            ..StopOptions::default()
        };
        if let Err(e) = self.runs.stop_run(&live.id, opts).await {
            tracing::warn!(run_id = live.id, error = %e, "stopping a taken-back start failed");
        }
        let mut st = self.lock();
        st.switching = false;
        st.run_id = None;
        st.mode = Mode::Off;
        if live.resumed_from.is_none() {
            st.bad_session.clone_from(&live.session_ref);
        }
    }

    /// The person's other messages came out of Captain's queue with the one taken back.
    async fn send_again(&self, live: &Run, others: Vec<String>) {
        for text in others {
            self.runs.forget_unread(&live.id, &text);
            self.lock().chat.send_again(&text);
            match self
                .runs
                .send_to_run(&live.id, &text, captain_adapters::Origin::User)
                .await
            {
                Ok(SendOutcome::Delivered | SendOutcome::Queued) => {}
                // `send_to_run` left a card with the text in Needs you.
                Ok(SendOutcome::AskedUser) => {
                    tracing::warn!(run_id = live.id, "a queued message was not sent again");
                }
                Err(e) => tracing::error!(error = %e, "a queued message was lost"),
            }
        }
    }

    async fn recalled(
        &self,
        live: &Run,
        row: Option<&CaptainMessage>,
        wire: &str,
        withdrawn: bool,
    ) -> Value {
        let text = row.map_or(wire, |m| m.body.as_str());
        let outcome = if withdrawn { "withdrawn" } else { "stopped" };
        self.runs.forget_unread(&live.id, text);
        if let Some(m) = row {
            if withdrawn {
                self.take_note_back(live, &m.turn_id).await;
                self.beside_taken_back(text, live.session_ref.as_deref())
                    .await;
            }
            self.record_logged(
                &live.id,
                &ChatRow {
                    turn_id: m.turn_id.clone(),
                    origin: Origin::User,
                    kind: CaptainMessageKind::Event,
                    body: format!("{RECALLED}{} {outcome}", m.id),
                    ok: None,
                },
            );
        }
        json!({ "messageId": row.map(|m| m.id.clone()), "text": text, "outcome": outcome })
    }

    /// The daemon's note under the message (task list, changed instructions) went with it.
    async fn take_note_back(&self, live: &Run, turn_id: &str) {
        let note = {
            let mut st = self.lock();
            if st.last_note.as_ref().is_none_or(|n| n.turn_id != turn_id) {
                return;
            }
            // Not empty, which would read the last one back from its file.
            "taken back".clone_into(&mut st.digest_seen);
            st.last_note.take()
        };
        let Some(note) = note else {
            return;
        };
        self.mention_again(note.mentions);
        if let Some(session) = live.session_ref.as_deref()
            && note.text.starts_with("[system] Your instructions changed")
        {
            write_seen(&self.opts.home, session, "taken back").await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, origin: Origin, kind: CaptainMessageKind, body: &str) -> CaptainMessage {
        CaptainMessage {
            id: id.into(),
            run_id: "r".into(),
            turn_id: "t".into(),
            origin,
            kind,
            body: body.into(),
            ok: None,
            created_at: "2026-12-21T00:00:00Z".into(),
        }
    }

    #[test]
    fn a_message_taken_back_makes_way_for_the_one_before_it() {
        use CaptainMessageKind::{Event, UserText};
        let mut items = vec![
            msg("m_1", Origin::User, UserText, "one"),
            msg("m_2", Origin::User, UserText, "two"),
            msg("m_3", Origin::Agent, UserText, "news"),
        ];
        assert_eq!(newest(&items).map(|m| m.id.as_str()), Some("m_2"));
        items.push(msg("m_4", Origin::User, Event, "recalled m_2 withdrawn"));
        assert_eq!(newest(&items).map(|m| m.id.as_str()), Some("m_1"));
    }
}
