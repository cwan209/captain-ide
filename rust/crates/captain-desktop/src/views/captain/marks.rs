//! 👍 and 👀 on messages in the chat (Luke 12/22: "加入点赞功能 instead of replying ok", "还有👁",
//! "我要的是这个眼睛": a 👀 pill, as in a group chat).
//! With 👎 and ❓ for what the person would otherwise type (Luke 12/22, "还有什么别的小气泡可以加的").
//! A thumbs-up is a message like any other, so Captain gets it and can act on it: the person's is
//! a quote of Captain's message with 👍, 👎 or ❓ under it, Captain's is a reply of only 👍. The chat puts
//! both on the message they are about. 👀 is no message: Captain has read this one.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::Deserialize as _;
use serde_json::Value;

use super::chat::{Item, Line, Page, Sent, Who};
use super::made;
use crate::store::model::unix_seconds;

pub const THUMB: &str = "👍";
pub const EYES: &str = "👀";
pub const DONE: &str = "✅";
pub const DOWN: &str = "👎";
pub const UNCLEAR: &str = "❓";

/// What the person can put on Captain's messages, in the order it is offered.
pub const GIVEN: [&str; 3] = [THUMB, DOWN, UNCLEAR];

/// Only a thumbs-up, whatever its skin tone.
#[must_use]
pub fn is_thumb(text: &str) -> bool {
    is_only(THUMB, text)
}

fn is_only(mark: &str, text: &str) -> bool {
    let tone = |c: char| matches!(c, '\u{1F3FB}'..='\u{1F3FF}' | '\u{FE0F}');
    text.trim()
        .strip_prefix(mark)
        .is_some_and(|rest| rest.chars().all(tone))
}

/// The quote of Captain's message that this one, from the person, puts a mark on, and the mark.
#[must_use]
pub fn given(text: &str) -> Option<(&str, &'static str)> {
    let (quote, rest) = text.trim().split_once("\n\n")?;
    let captain = quote.starts_with("> Captain: ") && !quote.contains('\n');
    let mark = GIVEN.into_iter().find(|m| is_only(m, rest))?;
    captain.then_some((quote, mark))
}

/// Which line each mark in `lines` belongs on: its own place → the message's and the mark. One whose
/// message is not there (an older page) is left out and shows as a message. `quote` is a
/// message's quote: of two that start the same the newer one gets the mark, the quote does not
/// tell them apart.
#[must_use]
pub fn placed(
    lines: &[&Line],
    quote: impl Fn(&Line) -> Option<String>,
) -> HashMap<usize, (usize, &'static str)> {
    let mut on = HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        let before = &lines[..i];
        let target = match line.who {
            // One that was stopped shows as a message: Captain had read it.
            Who::You if line.sent == Sent::Plain => given(&line.text).and_then(|(q, mark)| {
                let on = |l: &&Line| l.who == Who::Captain && quote(l).as_deref() == Some(q);
                Some((before.iter().rposition(on)?, mark))
            }),
            Who::Captain if is_thumb(&line.text) => {
                let theirs = |l: &&Line| l.who == Who::You && given(&l.text).is_none();
                before
                    .iter()
                    .rposition(|l| theirs(l) && l.turn == line.turn)
                    .or_else(|| before.iter().rposition(theirs))
                    .map(|to| (to, THUMB))
            }
            _ => None,
        };
        if let Some(target) = target {
            on.insert(i, target);
        }
    }
    on
}

/// How the daemon starts the message that gives Captain back what a restart, or the end of its own
/// process, cut off (`service/unanswered.rs`). A numbered list of the messages follows.
const GIVEN_BACK: [&str; 2] = [
    "Captain's daemon restarted",
    "Captain's process ended unexpectedly",
];

/// Captain died too often in a row: nobody works on what was given back until the person writes.
const GAVE_UP: &str = "Captain kept stopping; not started again";

/// The person's messages given back to Captain, by the turn that deals with them now. They get no
/// answer in their own turn, so without this they lost their 👀 for good.
fn given_back(items: &[Item]) -> HashMap<&str, Vec<&str>> {
    let mut by_turn = HashMap::new();
    for (at, i) in items.iter().enumerate() {
        let told = i.kind == "user_text"
            && i.origin == "system"
            && GIVEN_BACK.iter().any(|start| i.body.starts_with(start));
        if told {
            let listed = items[..at].iter().filter(|m| {
                m.kind == "user_text"
                    && m.origin == "user"
                    && i.body.contains(&format!(". The person: {}\n\n", m.body))
            });
            by_turn.insert(
                i.turn_id.as_str(),
                listed.map(|m| m.turn_id.as_str()).collect(),
            );
        }
    }
    by_turn
}

/// The turns of the person's messages that Captain is on, if it is working at all. One that waits
/// behind another input is not seen yet: only a step in its own turn says so.
fn seen(history: &Value, rest: &Rest) -> HashSet<String> {
    let Ok(page) = Page::deserialize(history) else {
        return HashSet::new();
    };
    let back = given_back(&page.items);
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
                // Given back in this one: whatever came before is over.
                if let Some(theirs) = back.get(turn) {
                    open.clear();
                    seen = theirs.iter().map(|t| (*t).to_owned()).collect();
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
            // A task Captain created for it: the answer is still to come.
            "event" if made::created(&i.kind, &i.body).is_some() => {}
            "event" if i.body == GAVE_UP => {
                open.clear();
                seen.clear();
            }
            // Answered, stopped or taken back. What came before it went into the same prompt or
            // was lost with an earlier session: nothing will answer it either.
            "assistant_text" | "event" => {
                if let Some(at) = open.iter().position(|(t, _)| *t == turn) {
                    for (t, _) in open.drain(..=at) {
                        seen.remove(t);
                    }
                    for t in back.get(turn).into_iter().flatten() {
                        seen.remove(*t);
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

/// A message without an answer of its own, so far.
struct Open<'a> {
    turn: &'a str,
    person: bool,
    /// An earlier turn was answered after this one was sent.
    passed: bool,
    /// Captain rested since, so it is not waiting any more.
    rested: bool,
}

/// The turns of the person's messages that Captain has certainly read, whatever it does now. This
/// comes from the history alone, so the 👀 is still there after a restart.
///
/// Claude can take a message sent while it works into the answer it is writing, and that turn then
/// never gets its own. So one that was there when an earlier turn was answered is read too, once
/// Captain went on to a later one or rested. One left behind without such an answer was lost with
/// its session, for all the history says, and gets nothing.
fn read_ones(history: &Value, rest: &Rest) -> HashSet<String> {
    let Ok(page) = Page::deserialize(history) else {
        return HashSet::new();
    };
    let back = given_back(&page.items);
    let mut open: Vec<Open<'_>> = Vec::new();
    let mut read = HashSet::new();
    for i in &page.items {
        let turn = i.turn_id.as_str();
        let person = i.origin == "user";
        let answer = i.kind == "assistant_text";
        if i.kind == "user_text" {
            let rested = rest.now() || !unix_seconds(&i.created_at).is_none_or(|at| rest.open(at));
            open.push(Open {
                turn,
                person,
                passed: false,
                rested,
            });
        } else if answer || i.kind == "tool_call" {
            if person {
                read.insert(turn.to_owned());
            }
            let theirs = back.get(turn).into_iter().flatten();
            read.extend(theirs.map(|t| (*t).to_owned()));
            if let Some(at) = open.iter().position(|o| o.turn == turn) {
                // It takes them in order. An answered one stays out, one at work stays in.
                for o in open.drain(..at + usize::from(answer)) {
                    if o.passed && o.person {
                        read.insert(o.turn.to_owned());
                    }
                }
            }
            if answer {
                for o in &mut open {
                    o.passed = true;
                }
            }
        }
    }
    let left = open.iter().filter(|o| o.person && o.passed && o.rested);
    read.extend(left.map(|o| o.turn.to_owned()));
    read
}

/// Shorter than this Captain only went from one message to the next that waited.
const RESTED: Duration = Duration::from_secs(1);

/// When Captain last rested. Claude can take a message sent while it works into the answer it is
/// writing, and nothing in the history says so: the message looked unread, and got the 👀 of the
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

    fn now(&self) -> bool {
        self.since.is_some()
    }

    /// Whether a message sent then can still be on Captain's desk.
    fn open(&self, at: i64) -> bool {
        at >= self.until
    }
}

/// Which of the person's messages Captain is on or has read, as far as the panel can tell.
#[derive(Debug, Default)]
pub struct Desk {
    rest: Rest,
    history: Rc<Value>,
    /// Only while Captain works.
    on: HashSet<String>,
    read: HashSet<String>,
}

impl Desk {
    pub fn read(&mut self, history: Rc<Value>) {
        self.history = history;
        self.look();
    }

    /// Told at every change whether Captain rests, with the time now, also in seconds since 1970.
    pub fn observe(&mut self, rests: bool, now: Instant, unix: i64) {
        let before = (self.rest.until, self.rest.now());
        self.rest.observe(rests, now, unix);
        if (self.rest.until, self.rest.now()) != before {
            self.look();
        }
    }

    /// Told when the person sends a message.
    pub fn sent(&mut self) {
        self.rest.sent();
        self.look();
    }

    fn look(&mut self) {
        self.on = seen(&self.history, &self.rest);
        self.read = read_ones(&self.history, &self.rest);
    }

    #[must_use]
    pub fn sees(&self, line: &Line, working: bool) -> bool {
        line.who == Who::You
            // Only what Captain had read can be stopped; the rest is taken back and gone.
            && (line.sent == Sent::Stopped
                || self.read.contains(&line.turn)
                || working && self.on.contains(&line.turn))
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

    fn on(lines: &[Line]) -> Vec<(usize, (usize, &'static str))> {
        let lines: Vec<&Line> = lines.iter().collect();
        let mut on: Vec<_> = placed(&lines, |l| Some(format!("> Captain: {}", l.text)))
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
        assert_eq!(
            given("> Captain: Done.\n\n👍"),
            Some(("> Captain: Done.", THUMB))
        );
        assert_eq!(given("> Captain: Done.\n\n👎").map(|g| g.1), Some(DOWN));
        assert_eq!(
            given("> Captain: Done.\n\n❓\u{FE0F}").map(|g| g.1),
            Some(UNCLEAR)
        );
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
        assert_eq!(on(&lines), [(2, (0, THUMB)), (5, (4, THUMB))]);
        lines[5].sent = Sent::Stopped;
        assert_eq!(on(&lines), [(2, (0, THUMB))]);
        lines[6].text = "> Captain: Done.\n\n👎".into();
        assert_eq!(on(&lines), [(2, (0, THUMB)), (6, (4, DOWN))]);
        lines.truncate(6);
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

    fn page(rows: &[(&str, &str, &str)]) -> Value {
        let items: Vec<Value> = rows
            .iter()
            .map(|(turn, origin, kind)| {
                json!({"turnId": turn, "origin": origin, "kind": kind, "body": "x"})
            })
            .collect();
        json!({ "items": items })
    }

    fn seen_in(rows: &[(&str, &str, &str)]) -> Vec<String> {
        let mut seen: Vec<_> = seen(&page(rows), &Rest::default()).into_iter().collect();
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

    #[test]
    fn a_message_captain_read_stays_marked() {
        let user = |turn, kind| (turn, "user", kind);
        let (ask, next) = (user("t_1", "user_text"), user("t_2", "user_text"));
        let (did, said) = (user("t_1", "tool_call"), user("t_1", "assistant_text"));
        let working = Rest::default();
        let mut resting = Rest::default();
        resting.observe(true, Instant::now(), 100);
        let read = |rows: &[(&str, &str, &str)], rest: &Rest| {
            let mut read: Vec<_> = read_ones(&page(rows), rest).into_iter().collect();
            read.sort_unstable();
            read
        };
        assert!(read(&[ask], &working).is_empty());
        assert!(read(&[ask], &resting).is_empty(), "not taken yet");
        assert_eq!(read(&[ask, did], &working), ["t_1"]);
        assert_eq!(read(&[ask, said], &resting), ["t_1"]);
        // Sent during the first: waits, or went into that answer. A rest or a later turn tells.
        assert_eq!(read(&[ask, next, said], &working), ["t_1"]);
        assert_eq!(read(&[ask, next, said], &resting), ["t_1", "t_2"]);
        let later = [user("t_3", "user_text"), user("t_3", "tool_call")];
        let went_on = [&[ask, next, said][..], &later].concat();
        assert_eq!(read(&went_on, &working), ["t_1", "t_2", "t_3"]);
        // Nothing was answered after it: lost with its session, for all we know.
        let lost = [&[ask, said, next][..], &later].concat();
        assert_eq!(read(&lost, &resting), ["t_1", "t_3"]);
        // An answer from before this page passes them too, and an agent's news is not marked.
        let old = ("t_0", "agent", "assistant_text");
        let news = ("t_4", "agent", "user_text");
        assert_eq!(read(&[ask, news, old], &resting), ["t_1"]);
    }

    #[test]
    fn a_message_given_back_after_a_restart_keeps_its_mark() {
        let row = |turn: &str, origin: &str, kind: &str, body: &str| json!({"turnId": turn, "origin": origin, "kind": kind, "body": body});
        let on = |rows: &[Value], rest: &Rest| {
            let page = json!({"items": rows});
            let sorted = |set: HashSet<String>| {
                let mut all: Vec<_> = set.into_iter().collect();
                all.sort_unstable();
                all
            };
            (sorted(seen(&page, rest)), sorted(read_ones(&page, rest)))
        };
        let none: [&str; 0] = [];
        for start in GIVEN_BACK {
            let told = format!(
                "{start} while you were working. Oldest first:\n\n1. The person: a story\n\n2. The person: and a poem\n\nCheck what you already did."
            );
            let mut rows = vec![
                row("t_0", "user", "user_text", "poem"),
                row("t_1", "user", "user_text", "a story"),
                row("t_2", "user", "user_text", "and a poem"),
                row("t_r", "system", "user_text", &told),
                row("t_3", "user", "user_text", "sent after it"),
            ];
            let (now, read) = on(&rows, &Rest::default());
            assert_eq!(now, ["t_1", "t_2"], "at work on them, not on the later one");
            assert_eq!(read, none);
            // Given up on: nobody is on them.
            let gave_up = [&rows[..4], &[row("t_r", "system", "event", GAVE_UP)]].concat();
            assert_eq!(on(&gave_up, &Rest::default()).0, none);

            rows.push(row("t_r", "system", "assistant_text", "Once upon a time"));
            let (now, read) = on(&rows, &Rest::default());
            assert_eq!(now, ["t_3"]);
            assert_eq!(read, ["t_1", "t_2"], "answered there");
        }
    }
}
