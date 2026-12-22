//! 👍 and 👁 on messages in the chat (Luke 12/22: "加入点赞功能 instead of replying ok", "还有👁").
//! A thumbs-up is a message like any other, so Captain gets it and can act on it: the person's is
//! a quote of Captain's message with 👍 under it, Captain's is a reply of only 👍. The chat puts
//! both on the message they are about. 👁 is no message: Captain is on this one now.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Deserialize as _;
use serde_json::Value;

use super::chat::{Line, Page, Sent, Who};
use crate::store::model::unix_seconds;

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
fn seen(history: &Value, rest: &Rest) -> HashSet<String> {
    let Ok(page) = Page::deserialize(history) else {
        return HashSet::new();
    };
    let mut open: Vec<(&str, bool)> = Vec::new();
    let mut seen = HashSet::new();
    for i in &page.items {
        let turn = i.turn_id.as_str();
        match i.kind.as_str() {
            "user_text" if !unix_seconds(&i.created_at).is_none_or(|at| rest.open(at)) => {}
            "user_text" => {
                if open.is_empty() && i.origin == "user" {
                    seen.insert(turn.to_owned());
                }
                open.push((turn, i.origin == "user"));
            }
            // What came before is over, for Captain takes them in order.
            "tool_call" => {
                if let Some(at) = open.iter().position(|o| *o == (turn, true)) {
                    for (t, _) in open.drain(..at) {
                        seen.remove(t);
                    }
                    seen.insert(turn.to_owned());
                }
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

/// Shorter than this Captain only went from one message to the next that waited.
const RESTED: Duration = Duration::from_secs(1);

/// When Captain last rested. Claude can take a message sent while it works into the answer it is
/// writing, and nothing in the history says so: the message looked unread, and got the 👁 of the
/// next one (Mac mini 12/22). A Captain that rested has nothing left from before.
#[derive(Debug, Default)]
struct Rest {
    since: Option<(Instant, i64)>,
    until: i64,
}

impl Rest {
    fn observe(&mut self, rests: bool, now: Instant, unix: i64) {
        if rests {
            self.since.get_or_insert((now, unix));
        } else if let Some((since, at)) = self.since.take()
            && now.duration_since(since) >= RESTED
        {
            self.until = at;
        }
    }

    /// The person writes now. To a Captain at rest, however short, this is the next message.
    fn sent(&mut self) {
        if let Some((_, at)) = self.since {
            self.until = at;
        }
    }

    /// Whether a message sent then can still be on Captain's desk.
    fn open(&self, at: i64) -> bool {
        at >= self.until
    }
}

/// Which of the person's messages Captain is on, as far as the panel can tell.
#[derive(Debug, Default)]
pub struct Desk {
    rest: Rest,
    history: Value,
    seen: HashSet<String>,
}

impl Desk {
    pub fn read(&mut self, history: Value) {
        self.history = history;
        self.seen = seen(&self.history, &self.rest);
    }

    /// Told at every change whether Captain rests, with the time now, also in seconds since 1970.
    pub fn observe(&mut self, rests: bool, now: Instant, unix: i64) {
        let before = self.rest.until;
        self.rest.observe(rests, now, unix);
        if self.rest.until != before {
            self.seen = seen(&self.history, &self.rest);
        }
    }

    /// Told when the person sends a message.
    pub fn sent(&mut self) {
        self.rest.sent();
        self.seen = seen(&self.history, &self.rest);
    }

    #[must_use]
    pub fn sees(&self, line: &Line) -> bool {
        line.who == Who::You && self.seen.contains(&line.turn)
    }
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

    #[test]
    fn a_captain_that_rested_left_nothing_open() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut rest = Rest::default();
        rest.observe(false, at(0), 100);
        rest.observe(true, at(5_000), 105);
        rest.observe(false, at(5_300), 105);
        assert!(rest.open(101), "only went on to the next message");
        rest.sent();
        assert!(rest.open(101), "sent while Captain works");
        rest.observe(true, at(9_000), 109);
        rest.observe(true, at(10_000), 110);
        rest.observe(false, at(12_000), 112);
        assert!(!rest.open(101));
        assert!(rest.open(111), "the one that woke it");
        rest.observe(true, at(20_000), 120);
        rest.sent();
        rest.observe(false, at(20_200), 120);
        assert!(!rest.open(111), "sent right after the answer");
        assert!(rest.open(120));
    }

    fn seen_in(rows: &[(&str, &str, &str)]) -> Vec<String> {
        let items: Vec<Value> = rows
            .iter()
            .map(|(turn, origin, kind)| {
                json!({"turnId": turn, "origin": origin, "kind": kind, "body": "x"})
            })
            .collect();
        let mut seen: Vec<_> = seen(&json!({ "items": items }), &Rest::default())
            .into_iter()
            .collect();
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
        // At work on the next one: the first is over.
        assert_eq!(seen_in(&[ask, next, ("t_2", "user", "tool_call")]), ["t_2"]);
        // Two in one prompt: the newer one's answer covers both.
        assert!(seen_in(&[ask, next, ("t_2", "user", "assistant_text")]).is_empty());
    }
}
