//! What Captain had not answered when its daemon went away. The person's messages were lost with it:
//! resumed without a word, Captain sat idle and never came back to them (real Claude, 12/22). Read
//! from the stored history, so it also works after a crash and after an older version's stop.
//!
//! The history cannot tell for certain: a message sent while Captain works may be answered in the
//! running turn or in one no hook announces. In doubt it is listed, and Captain, who has the
//! conversation, is told to check before it answers or does anything again.

use std::collections::HashSet;

use captain_adapters::claude_code::recall::same_message;
use captain_core::{
    AgentStatus, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Run,
};
use captain_protocol::{CaptainError, renamed};

use super::recall::RECALLED;
use super::{Captain, wire_text};
use crate::run_control::AgentEventMsg;

const CUT_OFF: &str = "Quoll's daemon restarted";
pub(super) const CRASHED: &str = "Quoll's process ended unexpectedly";
pub(super) const OUTAGE: &str = "Claude's servers could not be reached";
pub(super) const LIMIT: &str = "The usage limit was reached";

/// How the chat records a turn that an error ended (`chat.rs`).
const ERROR: &str = "error (";

/// The daemon's own upkeep: nothing is lost with it (the next checkpoint is asked for again).
const UPKEEP: [&str; 6] = [
    CUT_OFF,
    CRASHED,
    OUTAGE,
    LIMIT,
    "Checkpoint time",
    "Continue from the checkpoint above",
];

/// The daemon's own words to Captain, which nobody needs an answer to.
pub(super) fn is_upkeep(m: &CaptainMessage) -> bool {
    m.origin == Origin::System && UPKEEP.iter().any(|u| renamed(&m.body).starts_with(u))
}

/// The ids of the messages the person took back.
pub(super) fn recalled(items: &[CaptainMessage]) -> HashSet<&str> {
    items
        .iter()
        .filter(|m| m.kind == CaptainMessageKind::Event)
        .filter_map(|m| m.body.strip_prefix(RECALLED)?.split(' ').next())
        .collect()
}

fn is_told(body: &str) -> bool {
    let body = renamed(body);
    [CUT_OFF, CRASHED, OUTAGE, LIMIT]
        .iter()
        .any(|t| body.starts_with(t))
}

/// The messages, oldest first, that may have no answer. `busy`: Captain was in a turn at the end.
/// `unread`: what it was given and is not known to have dealt with, also when it reads as idle: it
/// had just answered one message, and those behind it had no turn yet.
fn unanswered<'a>(
    items: &'a [CaptainMessage],
    busy: bool,
    unread: &[String],
) -> Vec<&'a CaptainMessage> {
    use CaptainMessageKind::{AssistantText, Event, ToolCall, UserText};
    // Stopped on purpose, or with nothing left to answer: nothing before it comes back.
    let stopped = items
        .iter()
        .rposition(|m| m.kind == Event && renamed(&m.body).starts_with("Quoll stopped ("));
    let items = &items[stopped.map_or(0, |i| i + 1)..];
    let told: HashSet<&str> = items
        .iter()
        .filter(|m| m.kind == UserText && is_told(&m.body))
        .map(|m| m.turn_id.as_str())
        .collect();
    // What Captain says to its upkeep answers nobody who wrote just before or during it.
    let upkeep: HashSet<&str> = items
        .iter()
        .filter(|m| m.kind == UserText && is_upkeep(m) && !is_told(&m.body))
        .map(|m| m.turn_id.as_str())
        .collect();
    let mut closed: HashSet<&str> = HashSet::new();
    let mut ends: Vec<usize> = Vec::new();
    for (i, m) in items.iter().enumerate() {
        let ends_turn = match m.kind {
            // Notes to the person in the middle of a turn are `captain_say`; words between two
            // commands are followed by the next one.
            AssistantText => {
                m.origin != Origin::CaptainSay
                    && !(busy
                        && items[i + 1..]
                            .iter()
                            .any(|n| n.turn_id == m.turn_id && n.kind == ToolCall))
                    // Claude's own words about the error, or what it wrote before it.
                    && !items[i + 1..].iter().any(|n| {
                        n.turn_id == m.turn_id && n.kind == Event && n.body.starts_with(ERROR)
                    })
            }
            Event => m.body == "interrupted",
            _ => false,
        };
        if ends_turn {
            closed.insert(&m.turn_id);
            if !upkeep.contains(m.turn_id.as_str()) {
                ends.push(i);
            }
        }
    }
    // Messages that waited in Claude's queue get a turn of their own after the one they were sent
    // in: cut off there, they are older than the last answer.
    let since = match (ends.as_slice(), busy) {
        ([.., before, _], true) => before + 1,
        ([_], true) | ([], _) => 0,
        ([.., last], false) => last + 1,
    };
    // Its answer to being told covers what it was told about.
    let since = ends
        .iter()
        .rfind(|i| told.contains(items[**i].turn_id.as_str()))
        .map_or(since, |i| since.max(i + 1));
    let recalled = recalled(items);
    let unread: HashSet<usize> = unread
        .iter()
        .filter_map(|u| {
            // The same words may have been said and answered before.
            items
                .iter()
                .rposition(|m| m.kind == UserText && same_message(u, &m.body))
        })
        .collect();
    items
        .iter()
        .enumerate()
        .filter(|(i, m)| (*i >= since || unread.contains(i)) && m.kind == UserText && !is_upkeep(m))
        .map(|(_, m)| m)
        .filter(|m| !closed.contains(m.turn_id.as_str()) && !recalled.contains(m.id.as_str()))
        .collect()
}

pub(super) fn list<'a>(cut: impl IntoIterator<Item = &'a CaptainMessage>) -> String {
    cut.into_iter()
        .enumerate()
        .map(|(i, m)| {
            let who = if m.origin == Origin::User {
                "The person: "
            } else {
                ""
            };
            format!("{}. {who}{}", i + 1, wire_text(m.origin, &m.body))
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What Captain is told about them, starting with `why` ([`CUT_OFF`], [`CRASHED`],
/// [`OUTAGE`] or [`LIMIT`]).
pub(super) fn told(why: &str, cut: &[CaptainMessage]) -> String {
    let answer = if cut.iter().any(|m| m.origin == Origin::User) {
        " The person reads your reply to this message in the chat: answer them in it, as if they had just written, and do not mention this note."
    } else {
        ""
    };
    format!(
        "{why} while you were working, so your last turn may have been cut off. You may not have answered or handled these messages yet, oldest first:\n\n{}\n\nCheck what you already did about them before you act: a command may have run although you never saw its result (look with `capi`). Do nothing twice. Nobody saw what you wrote after that moment: if your last turn answered one of these, give that answer again. Leave out what you answered before it, and deal with the rest.{answer}",
        list(cut)
    )
}

/// The person's newest message that says `text` and has no answer of its own.
pub(super) fn open_row<'a>(items: &'a [CaptainMessage], text: &str) -> Option<&'a CaptainMessage> {
    use CaptainMessageKind::{AssistantText, UserText};
    let taken_back = recalled(items);
    items.iter().rfind(|m| {
        m.kind == UserText
            && m.origin == Origin::User
            && same_message(text, &m.body)
            && !taken_back.contains(m.id.as_str())
            && !items
                .iter()
                .any(|a| a.kind == AssistantText && a.turn_id == m.turn_id)
    })
}

impl Captain {
    /// Before a turn is over: which messages typed before its end got their answer in it.
    pub(super) async fn note_read(&self, m: &AgentEventMsg) {
        if !matches!(m.event, captain_adapters::AgentEvent::TurnEnded { .. }) {
            return;
        }
        let typed = {
            let st = self.lock();
            if st.run_id.as_deref() != Some(m.run_id.as_str()) {
                return;
            }
            st.chat.may_wait()
        };
        if !typed.is_empty() {
            let read = self.runs.read_by_last_answer(&m.run_id, typed).await;
            self.lock().chat.were_read(&read);
        }
    }

    /// Puts the person's `text`, which `run_id` never had as a prompt, into the chat: the app sends
    /// with `run.send`, which leaves that to the prompt's hook. The id of its turn.
    pub(super) fn record_unheard(&self, run_id: &str, text: &str) -> String {
        let row = super::ChatRow::persons(text);
        self.record_logged(run_id, &row);
        row.turn_id
    }

    /// The message for a Captain resumed by a new daemon, or `None` when it had answered everything.
    pub(super) fn cut_off_by_restart(&self, last: &Run) -> Result<Option<String>, CaptainError> {
        Ok(self.unanswered(last)?.map(|cut| told(CUT_OFF, &cut)))
    }

    /// The message for a Captain that sits at its prompt once `why` is over, `None` for nothing left.
    pub(super) fn cut_off_by(
        &self,
        why: &str,
        run_id: &str,
    ) -> Result<Option<String>, CaptainError> {
        let page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(500),
        })?;
        let cut: Vec<_> = unanswered(&page.items, false, &self.runs.maybe_unread(run_id))
            .into_iter()
            .cloned()
            .collect();
        Ok((!cut.is_empty()).then(|| told(why, &cut)))
    }

    /// What the ended Captain run `last` may not have answered, `None` for nothing.
    pub(super) fn unanswered(
        &self,
        last: &Run,
    ) -> Result<Option<Vec<CaptainMessage>>, CaptainError> {
        let state = self.store.query(|c| c.run_state_before_its_end(&last.id))?;
        // A message out of Claude's queue is worked on while the run still reads idle.
        let busy =
            state.is_some_and(|s| s != "idle") || last.agent_status == Some(AgentStatus::Working);
        let recent = CaptainHistoryParams {
            cursor: None,
            limit: Some(500),
        };
        let mut page = self.history(&recent)?;
        let mut unheard = self.runs.never_taken(&last.id);
        unheard.retain(|text| {
            open_row(&page.items, text).is_none() && !self.unrecorded.has(&last.id, text)
        });
        if !unheard.is_empty() {
            for text in &unheard {
                self.record_unheard(&last.id, text);
            }
            page = self.history(&recent)?;
        }
        let cut: Vec<_> = unanswered(&page.items, busy, &self.runs.maybe_unread(&last.id))
            .into_iter()
            .cloned()
            .collect();
        Ok((!cut.is_empty()).then_some(cut))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CaptainMessageKind::{AssistantText, Event, ToolCall, UserText};

    /// `turn`, origin, kind, body; the id is the position.
    fn history(rows: &[(&str, Origin, CaptainMessageKind, &str)]) -> Vec<CaptainMessage> {
        rows.iter()
            .enumerate()
            .map(|(i, (turn, origin, kind, body))| CaptainMessage {
                id: format!("m_{i}"),
                run_id: "r".into(),
                turn_id: (*turn).into(),
                origin: *origin,
                kind: *kind,
                body: (*body).into(),
                ok: None,
                created_at: "2026-12-22T00:00:00Z".into(),
            })
            .collect()
    }

    fn left(rows: &[(&str, Origin, CaptainMessageKind, &str)], busy: bool) -> Vec<String> {
        unanswered(&history(rows), busy, &[])
            .iter()
            .map(|m| m.body.clone())
            .collect()
    }

    const ME: Origin = Origin::User;
    const SYS: Origin = Origin::System;

    #[test]
    fn words_said_before_are_open_only_without_an_answer() {
        let rows = history(&[
            ("1", ME, UserText, "yes"),
            ("1", ME, AssistantText, "done"),
            ("2", ME, UserText, "and the docs"),
        ]);
        assert!(open_row(&rows, "yes").is_none());
        assert_eq!(open_row(&rows, "and the docs").unwrap().turn_id, "2");
    }

    #[test]
    fn an_answered_history_leaves_nothing() {
        let rows = [
            ("1", ME, UserText, "one"),
            ("2", ME, UserText, "sent meanwhile"),
            ("1", ME, AssistantText, "both"),
        ];
        assert!(left(&rows, false).is_empty());
        assert!(left(&[], true).is_empty());
    }

    #[test]
    fn what_waited_behind_an_answer_is_left_though_captain_reads_as_idle() {
        let rows = history(&[
            ("0", ME, UserText, "two"),
            ("0", ME, AssistantText, "answered"),
            ("1", ME, UserText, "one"),
            ("2", ME, UserText, "two"),
            ("3", ME, UserText, "three"),
            ("1", ME, AssistantText, "answered"),
        ]);
        let unread = ["two".to_owned(), "three".to_owned()];
        let left: Vec<_> = unanswered(&rows, false, &unread)
            .iter()
            .map(|m| m.id.as_str())
            .collect();
        assert_eq!(left, ["m_3", "m_4"]);
    }

    #[test]
    fn a_turn_cut_off_leaves_its_message_and_those_behind_it() {
        let rows = [
            ("0", ME, UserText, "old"),
            ("0", ME, AssistantText, "answered"),
            ("1", ME, UserText, "a story"),
            ("1", ME, AssistantText, "I will look first."),
            ("1", ME, ToolCall, "capi task tree"),
            ("1", Origin::CaptainSay, AssistantText, "On it."),
            ("2", ME, UserText, "two"),
            ("3", Origin::Agent, UserText, "Task x is now done"),
        ];
        assert_eq!(left(&rows, true), ["a story", "two", "Task x is now done"]);
    }

    #[test]
    fn messages_out_of_the_queue_are_older_than_the_last_answer() {
        let rows = [
            ("1", ME, UserText, "one"),
            ("2", ME, UserText, "two"),
            ("1", ME, AssistantText, "answer to one"),
        ];
        assert_eq!(left(&rows, true), ["two"]);
        assert!(left(&rows, false).is_empty());
    }

    #[test]
    fn what_was_taken_back_stopped_or_upkeep_stays_away() {
        let rows = [
            ("0", ME, UserText, "before Quoll stopped"),
            ("n", SYS, Event, "Quoll stopped (killed)"),
            ("1", ME, UserText, "taken back"),
            ("1", ME, Event, "recalled m_2 withdrawn"),
            ("2", ME, UserText, "escaped"),
            ("2", ME, Event, "interrupted"),
            ("3", SYS, UserText, "Checkpoint time (it has been a while)."),
        ];
        assert!(left(&rows, true).is_empty());
    }

    /// Exploratory I109, 12/24: neither came back after a restart.
    #[test]
    fn an_answer_to_upkeep_is_no_answer_to_the_person() {
        for upkeep in [
            "Checkpoint time (it has been a while).",
            "Continue from the checkpoint above.",
        ] {
            let rows = [
                ("1", ME, UserText, "one"),
                ("1", ME, AssistantText, "answered"),
                ("c", SYS, UserText, upkeep),
                ("2", ME, UserText, "two"),
                ("c", SYS, AssistantText, "Nothing new."),
            ];
            assert_eq!(left(&rows, false), ["two"]);
            assert_eq!(left(&rows[..2], false), Vec::<String>::new());
        }
    }

    /// Real Claude Code 12/24: in the dock its words about the error look like an answer.
    #[test]
    fn a_turn_that_an_error_ended_answered_nothing() {
        let failed = "error (api): API Error: Repeated 529 Overloaded errors";
        let rows = [
            ("0", ME, UserText, "zero"),
            ("0", ME, AssistantText, "answered"),
            ("1", ME, UserText, "one"),
            (
                "1",
                ME,
                AssistantText,
                "API Error: Repeated 529 Overloaded errors",
            ),
            ("1", ME, Event, failed),
            ("2", ME, UserText, "two"),
            ("2", ME, Event, failed),
        ];
        assert_eq!(left(&rows, false), ["one", "two"]);
    }

    #[test]
    fn told_once_it_is_told_again_only_if_that_was_cut_off_too() {
        for why in [CUT_OFF, CRASHED, OUTAGE, LIMIT] {
            let note = told(why, &history(&[("1", ME, UserText, "one")]));
            let mut rows = vec![("1", ME, UserText, "one"), ("t", SYS, UserText, &note)];
            assert_eq!(left(&rows, true), ["one"]);
            rows.push(("t", SYS, AssistantText, "here it is"));
            rows.push(("2", ME, UserText, "two"));
            assert_eq!(left(&rows, true), ["two"]);
        }
    }
}
