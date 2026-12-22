//! 👍 and 👁 on messages in the chat (Luke 12/22: "加入点赞功能 instead of replying ok", "还有👁").
//! A thumbs-up is a message like any other, so Captain gets it and can act on it: the person's is
//! a quote of Captain's message with 👍 under it, Captain's is a reply of only 👍. The chat puts
//! both on the message they are about. 👁 is no message: Captain is on this one now.

use std::collections::{HashMap, HashSet};

use serde::Deserialize as _;
use serde_json::Value;

use super::chat::{Line, Page, Sent, Who};

pub const THUMB: &str = "👍";

/// Only a thumbs-up, whatever its skin tone.
#[must_use]
pub fn is_thumb(text: &str) -> bool {
    let tone = |c: char| matches!(c, '\u{1F3FB}'..='\u{1F3FF}' | '\u{FE0F}');
    text.trim()
        .strip_prefix(THUMB)
        .is_some_and(|rest| rest.chars().all(tone))
}

/// The quote of Captain's message that this one, from the person, gives a thumbs-up.
#[must_use]
pub fn given(text: &str) -> Option<&str> {
    let (quote, rest) = text.trim().split_once("\n\n")?;
    let captain = quote.starts_with("> Captain: ") && !quote.contains('\n');
    (captain && is_thumb(rest)).then_some(quote)
}

/// Which line each thumbs-up in `lines` belongs on: its own place → the message's. One whose
/// message is not there (an older page) is left out and shows as a message. `quote` is a
/// message's quote: of two that start the same the newer one gets the mark, the quote does not
/// tell them apart.
#[must_use]
pub fn thumbs(lines: &[&Line], quote: impl Fn(&Line) -> Option<String>) -> HashMap<usize, usize> {
    let mut on = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        let before = &lines[..i];
        let target = match line.who {
            // One that was stopped shows as a message: Captain had read it.
            Who::You if line.sent == Sent::Plain => given(&line.text).and_then(|q| {
                before
                    .iter()
                    .rposition(|l| l.who == Who::Captain && quote(l).as_deref() == Some(q))
            }),
            Who::Captain if is_thumb(&line.text) => {
                let theirs = |l: &&Line| l.who == Who::You && given(&l.text).is_none();
                before
                    .iter()
                    .rposition(|l| theirs(l) && l.turn == line.turn)
                    .or_else(|| before.iter().rposition(theirs))
            }
            _ => None,
        };
        if let Some(target) = target {
            on.insert(i, target);
        }
    }
    on
}

/// The turns of the person's messages that Captain is on, if it is working at all. One that waits
/// behind another input is not seen yet: only a step in its own turn says so.
#[must_use]
pub fn seen(history: &Value) -> HashSet<String> {
    let Ok(page) = Page::deserialize(history) else {
        return HashSet::new();
    };
    let mut open: Vec<(&str, bool)> = Vec::new();
    let mut seen = HashSet::new();
    for i in &page.items {
        let turn = i.turn_id.as_str();
        match i.kind.as_str() {
            "user_text" => {
                if open.is_empty() && i.origin == "user" {
                    seen.insert(turn.to_owned());
                }
                open.push((turn, i.origin == "user"));
            }
            "tool_call" if open.contains(&(turn, true)) => {
                seen.insert(turn.to_owned());
            }
            // Answered, stopped or taken back. What came before it went into the same prompt or
            // was lost with an earlier session: nothing will answer it either.
            "assistant_text" | "event" => {
                if let Some(at) = open.iter().position(|(t, _)| *t == turn) {
                    for (t, _) in open.drain(..=at) {
                        seen.remove(t);
                    }
                    if let Some((next, true)) = open.first() {
                        seen.insert((*next).to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(who: Who, turn: &str, text: &str) -> Line {
        Line {
            who,
            text: text.into(),
            at: None,
            sent: Sent::Plain,
            turn: turn.into(),
        }
    }

    fn on(lines: &[Line]) -> Vec<(usize, usize)> {
        let lines: Vec<&Line> = lines.iter().collect();
        let mut on: Vec<_> = thumbs(&lines, |l| Some(format!("> Captain: {}", l.text)))
            .into_iter()
            .collect();
        on.sort_unstable();
        on
    }

    #[test]
    fn only_a_bare_thumb_is_one() {
        for yes in ["👍", " 👍\n", "👍🏽", "👍\u{FE0F}"] {
            assert!(is_thumb(yes), "{yes}");
        }
        for no in ["", "👍 好", "👍👍", "ok"] {
            assert!(!is_thumb(no), "{no}");
        }
        assert_eq!(given("> Captain: Done.\n\n👍"), Some("> Captain: Done."));
        for no in ["👍", "> 我: x\n\n👍", "> Captain: Done.\n\n👍 go"] {
            assert_eq!(given(no), None, "{no}");
        }
    }

    #[test]
    fn a_thumb_goes_on_the_message_it_is_about() {
        let mut lines = vec![
            line(Who::You, "t_1", "以后都用中文"),
            line(Who::You, "t_2", "进度？"),
            line(Who::Captain, "t_1", "👍"),
            line(Who::Captain, "t_2", "Done."),
            line(Who::Captain, "t_3", "Done."),
            line(Who::You, "t_4", "> Captain: Done.\n\n👍"),
            line(Who::You, "t_5", "> Captain: long gone\n\n👍"),
        ];
        assert_eq!(on(&lines), [(2, 0), (5, 4)]);
        lines[5].sent = Sent::Stopped;
        assert_eq!(on(&lines), [(2, 0)]);
        assert!(on(&lines[2..3]).is_empty());
    }

    fn seen_in(rows: &[(&str, &str, &str)]) -> Vec<String> {
        let items: Vec<Value> = rows
            .iter()
            .map(|(turn, origin, kind)| {
                json!({"turnId": turn, "origin": origin, "kind": kind, "body": "x"})
            })
            .collect();
        let mut seen: Vec<_> = seen(&json!({ "items": items })).into_iter().collect();
        seen.sort_unstable();
        seen
    }

    #[test]
    fn captain_sees_a_message_when_nothing_is_before_it() {
        let ask = ("t_1", "user", "user_text");
        let answer = ("t_1", "user", "assistant_text");
        assert_eq!(seen_in(&[ask]), ["t_1"]);
        assert!(seen_in(&[ask, answer]).is_empty());
        assert!(seen_in(&[ask, ("t_1", "user", "event")]).is_empty());
        // The next one waits until the first is answered.
        let next = ("t_2", "user", "user_text");
        assert_eq!(seen_in(&[ask, next]), ["t_1"]);
        assert_eq!(seen_in(&[ask, next, answer]), ["t_2"]);
        // Behind an agent's news, until Captain does something for it.
        let news = ("t_0", "agent", "user_text");
        assert!(seen_in(&[news, ask]).is_empty());
        assert_eq!(seen_in(&[news, ask, ("t_1", "user", "tool_call")]), ["t_1"]);
        assert_eq!(
            seen_in(&[news, ask, ("t_0", "agent", "assistant_text")]),
            ["t_1"]
        );
        // Two in one prompt: the newer one's answer covers both.
        assert!(seen_in(&[ask, next, ("t_2", "user", "assistant_text")]).is_empty());
    }
}
