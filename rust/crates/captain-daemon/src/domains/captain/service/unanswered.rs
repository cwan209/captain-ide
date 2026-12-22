//! What Captain had not answered when its daemon went away. The person's messages were lost with it:
//! resumed without a word, Captain sat idle and never came back to them (real Claude, 12/22). Read
//! from the stored history, so it also works after a crash and after an older version's stop.
//!
//! The history cannot tell for certain: a message sent while Captain works may be answered in the
//! running turn or in one no hook announces. In doubt it is listed, and Captain, who has the
//! conversation, is told to check before it answers or does anything again.

use std::collections::HashSet;

use captain_core::{
    AgentStatus, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Run,
};
use captain_protocol::CaptainError;

use super::recall::RECALLED;
use super::{Captain, wire_text};

const CUT_OFF: &str = "Captain's daemon restarted";

/// The daemon's own upkeep: nothing is lost with it (the next checkpoint is asked for again).
const UPKEEP: [&str; 3] = [
    CUT_OFF,
    "Checkpoint time",
    "Continue from the checkpoint above",
];

/// The messages, oldest first, that may have no answer. `busy`: Captain was in a turn at the end.
fn unanswered(items: &[CaptainMessage], busy: bool) -> Vec<&CaptainMessage> {
    use CaptainMessageKind::{AssistantText, Event, ToolCall, UserText};
    // Its end was shown to the person then ("Captain stopped"): nothing before it comes back.
    let stopped = items
        .iter()
        .rposition(|m| m.kind == Event && m.body.starts_with("Captain stopped ("));
    let items = &items[stopped.map_or(0, |i| i + 1)..];
    let told: HashSet<&str> = items
        .iter()
        .filter(|m| m.kind == UserText && m.body.starts_with(CUT_OFF))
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
            }
            Event => m.body == "interrupted",
            _ => false,
        };
        if ends_turn {
            closed.insert(&m.turn_id);
            ends.push(i);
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
    let recalled: HashSet<&str> = items
        .iter()
        .filter(|m| m.kind == Event)
        .filter_map(|m| m.body.strip_prefix(RECALLED)?.split(' ').next())
        .collect();
    let upkeep = |m: &CaptainMessage| {
        m.origin == Origin::System && UPKEEP.iter().any(|u| m.body.starts_with(u))
    };
    items[since..]
        .iter()
        .filter(|m| m.kind == UserText && !upkeep(m))
        .filter(|m| !closed.contains(m.turn_id.as_str()) && !recalled.contains(m.id.as_str()))
        .collect()
}

/// What Captain is told about them.
fn told(cut: &[&CaptainMessage]) -> String {
    let list: Vec<String> = cut
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let who = if m.origin == Origin::User {
                "The person: "
            } else {
                ""
            };
            format!("{}. {who}{}", i + 1, wire_text(m.origin, &m.body))
        })
        .collect();
    let answer = if cut.iter().any(|m| m.origin == Origin::User) {
        " The person reads your reply to this message in the chat: answer them in it, as if they had just written, and do not mention this note."
    } else {
        ""
    };
    format!(
        "{CUT_OFF} while you were working, so your last turn may have been cut off. You may not have answered or handled these messages yet, oldest first:\n\n{}\n\nCheck what you already did about them before you act: a command may have run although you never saw its result (look with `capi`). Do nothing twice, and leave out what you already answered. Then deal with the rest.{answer}",
        list.join("\n\n")
    )
}

impl Captain {
    /// The message for a Captain resumed after `last`, or `None` when it had answered everything.
    pub(super) fn unanswered(&self, last: &Run) -> Result<Option<String>, CaptainError> {
        let state = self
            .store
            .query(|c| c.run_state_when_interrupted(&last.id))?;
        // A message out of Claude's queue is worked on while the run still reads idle.
        let busy =
            state.is_some_and(|s| s != "idle") || last.agent_status == Some(AgentStatus::Working);
        let page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(500),
        })?;
        let cut = unanswered(&page.items, busy);
        Ok((!cut.is_empty()).then(|| told(&cut)))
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
        unanswered(&history(rows), busy)
            .iter()
            .map(|m| m.body.clone())
            .collect()
    }

    const ME: Origin = Origin::User;
    const SYS: Origin = Origin::System;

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
            ("0", ME, UserText, "before Captain stopped"),
            ("n", SYS, Event, "Captain stopped (killed)"),
            ("1", ME, UserText, "taken back"),
            ("1", ME, Event, "recalled m_2 withdrawn"),
            ("2", ME, UserText, "escaped"),
            ("2", ME, Event, "interrupted"),
            ("3", SYS, UserText, "Checkpoint time (it has been a while)."),
        ];
        assert!(left(&rows, true).is_empty());
    }

    #[test]
    fn told_once_it_is_told_again_only_if_that_was_cut_off_too() {
        let note = told(
            &history(&[("1", ME, UserText, "one")])
                .iter()
                .collect::<Vec<_>>(),
        );
        let mut rows = vec![("1", ME, UserText, "one"), ("t", SYS, UserText, &note)];
        assert_eq!(left(&rows, true), ["one"]);
        rows.push(("t", SYS, AssistantText, "here it is"));
        rows.push(("2", ME, UserText, "two"));
        assert_eq!(left(&rows, true), ["two"]);
    }
}
