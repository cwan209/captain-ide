//! The fresh session after a checkpoint. What the person or an agent wrote while the last session
//! was busy with its checkpoint stood in the chat, but no session ever read it, and the fresh one
//! was told that nothing new had arrived (exploratory TQ98, 12/24). They are in the last session's
//! queue by then, so it answers them first and the fresh one hears of it. What it still leaves goes
//! to the fresh one after its brief, under the turns they already have.

use std::time::Duration;

use captain_core::{
    AgentStatus, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Run, RunState,
};
use captain_protocol::renamed;

use super::unanswered::{is_upkeep, list, open_row, recalled};
use super::{Captain, adapter_origin};
use crate::domains::captain::chat::{Pending, Waiting};
use crate::run_control::{SendOutcome, short_id};

/// How long a session that has messages left may sit idle before the fresh one gets them.
const TAKES_UP: Duration = Duration::from_secs(5);
/// The most of the last session's own words that are handed on.
const LAST_WORDS: usize = 1_500;

/// What the ending session `run` was given since it was told to write its checkpoint and is not in
/// `waiting`, and the last thing it said since. The checkpoint may say nothing of either.
fn since_checkpoint<'a>(
    items: &'a [CaptainMessage],
    run: &str,
    waiting: &Waiting,
) -> (Vec<&'a CaptainMessage>, Option<&'a str>) {
    use CaptainMessageKind::{AssistantText, Event, UserText};
    let Some(written) = items.iter().rposition(|m| {
        m.run_id == run && m.kind == Event && renamed(&m.body).starts_with("Checkpoint ")
    }) else {
        return (Vec::new(), None);
    };
    // Written because the daemon asked: what came while Captain wrote it counts too. A request it
    // left alone, and went on to other turns from, is not what this checkpoint answers.
    let from = items[..written]
        .iter()
        .rposition(|m| {
            m.run_id == run && m.kind == UserText && m.body.starts_with("Checkpoint time")
        })
        .filter(|&i| {
            !items[i..written]
                .iter()
                .any(|m| m.kind == AssistantText && m.turn_id != items[i].turn_id)
        })
        .unwrap_or(written);
    let taken_back = recalled(items);
    let heard = items[from..]
        .iter()
        .filter(|m| m.kind == UserText && !is_upkeep(m) && !taken_back.contains(m.id.as_str()))
        .filter(|m| !waiting.each().any(|(turn, ..)| turn == m.turn_id))
        .collect();
    let said = items[from..]
        .iter()
        .rfind(|m| m.kind == AssistantText)
        .map(|m| m.body.as_str());
    (heard, said)
}

/// What the fresh session is told first, behind the checkpoint. The desktop chat knows it by its
/// first words (`HOUSEKEEPING` in its `quiet.rs`) and shows no reply to it.
fn brief(heard: &[&CaptainMessage], said: Option<&str>, waiting: usize) -> String {
    let heard = if heard.is_empty() {
        String::new()
    } else {
        let said = said.map_or_else(String::new, |said| {
            let short: String = said.chars().take(LAST_WORDS).collect();
            let more = if short.len() < said.len() { "…" } else { "" };
            format!("The last thing it said:\n\n{short}{more}\n\n")
        });
        format!(
            " These messages reached the last session while it wrote that checkpoint, which may not mention them:\n\n{}\n\n{said}Take them as dealt with and do nothing twice, but look with `capi` when that matters. If one plainly was not, deal with it now and tell the person with `capi captain say`.",
            list(heard.iter().copied())
        )
    };
    let next = match (waiting, heard.is_empty()) {
        (0, true) => " Nothing new has arrived yet.".to_owned(),
        (0, false) => String::new(),
        (n, _) => format!(
            " Next you get {n} message{} that nobody has answered. The last session may have begun on the first: look before you do something again.",
            if n == 1 { "" } else { "s" }
        ),
    };
    format!(
        "Continue from the checkpoint above.{heard}{next} Unless another message came with this, answer this one with only \"ok\"."
    )
}

impl Captain {
    /// A turn of `run` ended after it wrote its checkpoint. Ended with messages in its queue, it
    /// begins on the first while it is told to exit, and the fresh session does the same again.
    pub(super) async fn turn_after_checkpoint(&self, run: &str) {
        let left = self.turns_left();
        if left > 0 {
            tokio::time::sleep(TAKES_UP).await;
            let busy = self.live().is_none_or(|r| {
                r.id != run
                    || r.state != RunState::Idle
                    || r.agent_status == Some(AgentStatus::Working)
            });
            // It went on: the end of that turn comes here again.
            if busy || self.turns_left() != left {
                return;
            }
        }
        self.rotate(None).await;
    }

    fn turns_left(&self) -> usize {
        let st = self.lock();
        st.chat.pending_turns() + st.chat.next_by_itself()
    }

    /// End the session that checkpointed and start a fresh one from the checkpoint.
    pub(super) async fn rotate(&self, expected: Option<String>) {
        let _g = self.serial.lock().await;
        let target = {
            let mut st = self.lock();
            let t = expected.or_else(|| st.rotate_after.clone());
            st.rotate_after = None;
            t
        };
        let Some(live) = self.live() else { return };
        if target.as_deref() != Some(live.id.as_str()) || !self.daemon_driven() {
            return;
        }
        let mut waiting = {
            let mut st = self.lock();
            st.afresh = Some((None, None));
            st.chat.waiting().sent()
        };
        self.stop_for_switch(Some(&live)).await;
        let text = {
            let page = self.history(&CaptainHistoryParams {
                cursor: None,
                limit: Some(500),
            });
            let items = match page {
                Ok(p) => p.items,
                Err(e) => {
                    tracing::error!(error = %e, "captain: no history for the fresh session");
                    Vec::new()
                }
            };
            self.add_unread(&live, &items, &mut waiting).await;
            let (heard, said) = since_checkpoint(&items, &live.id, &waiting);
            brief(&heard, said, waiting.each().count())
        };
        // Through deliver, so the first input is a dock row: it is what makes the new session one
        // that can be resumed later (resumableRun).
        let p = Pending {
            origin: Origin::System,
            text,
        };
        match self.deliver(p).await {
            Ok((_, run_id, _)) => {
                self.lock().afresh = Some((Some(run_id.clone()), None));
                let was = short_id(&live.id);
                self.note(
                    &run_id,
                    &format!("Fresh session from the checkpoint (was {was})"),
                );
                self.hand_on(&live, &run_id, waiting).await;
            }
            Err(e) => {
                self.lock().afresh = None;
                tracing::error!(error = %e, "captain rotation failed");
                if waiting.each().next().is_some() {
                    self.ask_after_crashes(&numbered(&waiting));
                }
            }
        }
    }

    /// Adds what the person wrote straight into the ended session, as the app does, and it did not
    /// read. Unless Claude took it as a prompt it is not in the chat, nor among its turns.
    async fn add_unread(&self, last: &Run, items: &[CaptainMessage], waiting: &mut Waiting) {
        let known = |waiting: &Waiting, text: &str| waiting.each().any(|(_, _, w)| w == text);
        for text in self.runs.left_in_queue(last).await {
            if !known(waiting, &text)
                && let Some(row) = open_row(items, &text)
            {
                waiting.add(&row.turn_id, &text);
            }
        }
        let sent: Vec<String> = waiting.each().map(|(_, _, w)| w.to_owned()).collect();
        for text in self.runs.never_taken(&last.id) {
            if !sent.contains(&text) {
                waiting.add(&self.record_unheard(&last.id, &text), &text);
            }
        }
    }

    /// Gives `run_id` what `last` left unanswered. Each keeps its turn: the reply stands under the
    /// message, which is not in the chat a second time.
    async fn hand_on(&self, last: &Run, run_id: &str, waiting: Waiting) {
        let each: Vec<(Origin, String)> = waiting
            .each()
            .map(|(_, origin, wire)| (origin, wire.to_owned()))
            .collect();
        self.lock().chat.rewait(waiting);
        for (origin, wire) in each {
            match self
                .runs
                .send_to_run(run_id, &wire, adapter_origin(origin))
                .await
            {
                Ok(SendOutcome::Delivered | SendOutcome::Queued) => {
                    self.runs.forget_unread(&last.id, &wire);
                }
                // `send_to_run` left a card with the text in Needs you.
                Ok(SendOutcome::AskedUser) => {
                    tracing::warn!(run_id, "a message was not handed to the fresh session");
                }
                Err(e) => tracing::error!(error = %e, "a message for the fresh session was lost"),
            }
        }
    }
}

fn numbered(waiting: &Waiting) -> String {
    waiting
        .each()
        .enumerate()
        .map(|(i, (_, _, wire))| format!("{}. {wire}", i + 1))
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::captain::chat::Chat;
    use CaptainMessageKind::{AssistantText, Event, UserText};

    fn row(turn: &str, origin: Origin, kind: CaptainMessageKind, body: &str) -> CaptainMessage {
        CaptainMessage {
            id: format!("m_{turn}_{}", body.len()),
            run_id: "r".into(),
            turn_id: turn.into(),
            origin,
            kind,
            body: body.into(),
            ok: None,
            created_at: "2026-12-24T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn a_fresh_session_hears_what_came_during_the_checkpoint() {
        let mut chat = Chat::default();
        let (queued, ..) = chat.input(Origin::User, "queued", None);
        let waiting = chat.waiting().sent();
        let rows = [
            row("a", Origin::User, UserText, "before"),
            row("a", Origin::User, AssistantText, "answered before"),
            row("n", Origin::System, UserText, "Checkpoint time (x). Run …"),
            row("b", Origin::User, UserText, "while it wrote"),
            row("e", Origin::System, Event, "Checkpoint 1a2b written"),
            row(&queued, Origin::User, UserText, "queued"),
            row("n", Origin::System, AssistantText, "Done, and yes."),
        ];
        let (heard, said) = since_checkpoint(&rows, "r", &waiting);
        let bodies: Vec<_> = heard.iter().map(|m| m.body.as_str()).collect();
        assert_eq!(bodies, ["while it wrote"]);
        let text = brief(&heard, said, 1);
        assert!(text.contains("1. The person: while it wrote"), "{text}");
        assert!(text.contains("Done, and yes."), "{text}");
        assert!(text.contains("Next you get 1 message "), "{text}");
        assert!(!text.contains("Nothing new"), "{text}");
    }

    #[test]
    fn a_request_left_alone_long_ago_is_not_where_the_checkpoint_began() {
        let rows = [
            row("n", Origin::System, UserText, "Checkpoint time (x). Run …"),
            row("n", Origin::System, AssistantText, "ok"),
            row("a", Origin::User, UserText, "hours of work"),
            row("a", Origin::User, AssistantText, "done"),
            row("e", Origin::System, Event, "Checkpoint 1a2b written"),
        ];
        let none = Chat::default().waiting();
        assert!(since_checkpoint(&rows, "r", &none).0.is_empty());
        assert!(brief(&[], None, 0).contains("Nothing new has arrived yet"));
    }
}
