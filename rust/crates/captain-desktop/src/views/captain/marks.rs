//! 👍 and 👀 on messages in the chat (Luke 12/22: "加入点赞功能 instead of replying ok", "还有👁",
//! "我要的是这个眼睛": a 👀 pill, as in a group chat).
//! With 👎 and ❓ for what the person would otherwise type (Luke 12/22, "还有什么别的小气泡可以加的").
//! A thumbs-up is a message like any other, so Captain gets it and can act on it: the person's is
//! a quote of Captain's message with 👍, 👎 or ❓ under it, Captain's is a reply of only 👍 or 👀. The chat
//! puts both on the message they are about.
//!
//! 👀 stands in for an answer, so it is never beside one (Luke 12/22, "Now every message has an eye",
//! "应该是放了眼睛就不用回复了"): it shows while Captain has read a message and not answered it yet, and stays
//! only when 👀 is all Captain says back.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use captain_protocol::renamed;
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

/// The mark that is all Captain says here: 👍 for "ok", 👀 for "read, nothing to add".
#[must_use]
pub fn bare(text: &str) -> Option<&'static str> {
    [THUMB, EYES].into_iter().find(|m| is_only(m, text))
}

/// Only that mark, whatever its skin tone.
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
    let captain = words(quote).is_some() && !quote.contains('\n');
    let mark = GIVEN.into_iter().find(|m| is_only(m, rest))?;
    captain.then_some((quote, mark))
}

/// What a quote of Captain's message quotes, also one from before the product was renamed.
fn words(quote: &str) -> Option<&str> {
    let old = || quote.strip_prefix("> Captain: ");
    quote.strip_prefix("> Quoll: ").or_else(old)
}

const FROM_END: &str = " from the end)";

/// The quote in a mark on a message with `newer` ones after it that have the same quote. Captain
/// reads it too, and could not tell either which "Done." a 👎 is about.
#[must_use]
pub fn about(quote: &str, newer: usize) -> String {
    match newer {
        0 => quote.to_owned(),
        n => format!("{quote} (number {}{FROM_END}", n + 1),
    }
}

/// The reverse of [`about`], for one with newer ones.
fn numbered(quote: &str) -> Option<(&str, usize)> {
    let (quote, n) = quote.strip_suffix(FROM_END)?.rsplit_once(" (number ")?;
    Some((quote, n.parse::<usize>().ok()?.checked_sub(1)?))
}

/// Which line each mark in `lines` belongs on: its own place → the message's and the mark. One whose
/// message is not there (an older page) is left out and shows as a message. `quote` is a
/// message's quote, which [`about`] numbers when a newer one starts the same.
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
                let nth = |q: &str, newer: usize| {
                    let same = |l: &Line| {
                        l.who == Who::Captain && quote(l).as_deref().and_then(words) == words(q)
                    };
                    (0..i).rev().filter(|at| same(before[*at])).nth(newer)
                };
                let to = nth(q, 0).or_else(|| numbered(q).and_then(|(q, newer)| nth(q, newer)));
                Some((to?, mark))
            }),
            Who::Captain => bare(&line.text).and_then(|mark| {
                let theirs = |l: &&Line| l.who == Who::You && given(&l.text).is_none();
                before
                    .iter()
                    .rposition(|l| theirs(l) && l.turn == line.turn)
                    .or_else(|| before.iter().rposition(theirs))
                    .map(|to| (to, mark))
            }),
            Who::You => None,
        };
        if let Some(target) = target {
            on.insert(i, target);
        }
    }
    on
}

/// How the daemon starts the message that gives Captain back what a restart, the end of its own
/// process, an outage of Claude's servers or the usage limit cut off (`service/unanswered.rs`). A
/// numbered list of the messages follows.
const GIVEN_BACK: [&str; 4] = [
    "Quoll's daemon restarted",
    "Quoll's process ended unexpectedly",
    "Claude's servers could not be reached",
    "The usage limit was reached",
];

/// A note of the daemon after which nobody works on what is unanswered until the person writes:
/// Captain was stopped, died too often in a row or lost its session.
fn gave_up(note: &str) -> bool {
    let note = &*renamed(note);
    note.starts_with("Quoll stopped (")
        || note == "Quoll kept stopping; not started again"
        || note.ends_with("; the next message starts a fresh one")
}

/// The person's messages given back to Captain, by the turn that deals with them now. They get no
/// answer in their own turn, so without this they lost their 👀 for good.
fn given_back(items: &[Item]) -> HashMap<&str, Vec<&str>> {
    let mut by_turn = HashMap::new();
    for (at, i) in items.iter().enumerate() {
        let told = i.kind == "user_text"
            && i.origin == "system"
            && GIVEN_BACK
                .iter()
                .any(|start| renamed(&i.body).starts_with(start));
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

/// The turns of the person's messages that Captain has not answered and is on. One that waits behind
/// another input is not seen yet: only a step in its own turn says so. `true` when the history
/// itself says that Captain got it, `false` when that holds only while Captain works.
///
/// With them, whether what Captain does now is for the person: a message of theirs waits, or the
/// newest step was in the turn of one. Captain also works on agents' reports and on the daemon's
/// own errands.
fn seen(history: &Value, rest: &Rest) -> (HashMap<String, bool>, bool) {
    let Ok(page) = Page::deserialize(history) else {
        return (HashMap::new(), false);
    };
    let back = given_back(&page.items);
    let mut open: Vec<(&str, bool)> = Vec::new();
    let mut seen = HashMap::new();
    let mut theirs: HashSet<&str> = HashSet::new();
    let mut now_on = "";
    for i in &page.items {
        let turn = i.turn_id.as_str();
        if matches!(i.kind.as_str(), "tool_call" | "assistant_text") {
            now_on = turn;
        }
        match i.kind.as_str() {
            "user_text" if !unix_seconds(&i.created_at).is_none_or(|at| rest.open(at)) => {}
            "user_text" => {
                if i.origin == "user" || back.get(turn).is_some_and(|b| !b.is_empty()) {
                    theirs.insert(turn);
                } else if open.is_empty() {
                    // Everything before it is answered, so this is what Captain goes on with.
                    now_on = turn;
                }
                if open.is_empty() && i.origin == "user" {
                    seen.insert(turn.to_owned(), false);
                }
                // Given back in this one: whatever came before is over.
                if let Some(given) = back.get(turn) {
                    open.clear();
                    seen = given.iter().map(|t| ((*t).to_owned(), true)).collect();
                }
                open.push((turn, i.origin == "user"));
            }
            // What came before is over, for Captain takes them in order.
            "tool_call" => {
                if let Some(at) = open.iter().position(|o| *o == (turn, true)) {
                    for (t, _) in open.drain(..at) {
                        seen.remove(t);
                    }
                    seen.insert(turn.to_owned(), true);
                }
            }
            // A task Captain created for it: the answer is still to come.
            "event" if made::created(&i.kind, &i.body).is_some() => {}
            "event" if gave_up(&i.body) => {
                now_on = "";
                open.clear();
                seen.clear();
            }
            // That message alone is off the desk; Captain goes on with the one before it.
            "event" if i.body.starts_with("recalled ") => {
                if let Some(at) = open.iter().position(|(t, _)| *t == turn) {
                    open.remove(at);
                    seen.remove(turn);
                    if at == 0
                        && let Some((next, true)) = open.first()
                    {
                        seen.insert((*next).to_owned(), false);
                    }
                }
            }
            // Any other note the daemon writes into a turn ends nothing: "Resumed after the daemon
            // restarted" took the 👀 away 15 s before the answer (Mac mini 12/23).
            "event" if i.origin == "system" && i.body != "interrupted" => {}
            // Answered, stopped or taken back. What came before it went into the same prompt or
            // was lost with an earlier session: nothing will answer it either.
            "assistant_text" | "event" => {
                if i.kind == "event" && now_on == turn {
                    now_on = "";
                }
                if let Some(at) = open.iter().position(|(t, _)| *t == turn) {
                    for (t, _) in open.drain(..=at) {
                        seen.remove(t);
                    }
                    for t in back.get(turn).into_iter().flatten() {
                        seen.remove(*t);
                    }
                    if let Some((next, true)) = open.first() {
                        seen.insert((*next).to_owned(), false);
                    }
                }
            }
            _ => {}
        }
    }
    let waits = open.iter().any(|(t, _)| theirs.contains(t));
    (seen, waits || theirs.contains(now_on))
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

    /// Whether a message sent then can still be on Captain's desk.
    fn open(&self, at: i64) -> bool {
        at >= self.until
    }
}

/// Which of the person's messages Captain has read and not answered, as far as the panel can tell.
#[derive(Debug, Default)]
pub struct Desk {
    rest: Rest,
    history: Rc<Value>,
    on: HashMap<String, bool>,
    for_person: bool,
}

impl Desk {
    pub fn read(&mut self, history: Rc<Value>) {
        self.history = history;
        self.look();
    }

    /// Told at every change whether Captain rests, with the time now, also in seconds since 1970.
    pub fn observe(&mut self, rests: bool, now: Instant, unix: i64) {
        let before = self.rest.until;
        self.rest.observe(rests, now, unix);
        if self.rest.until != before {
            self.look();
        }
    }

    /// Told when the person sends a message.
    pub fn sent(&mut self) {
        self.rest.sent();
        self.look();
    }

    fn look(&mut self) {
        (self.on, self.for_person) = seen(&self.history, &self.rest);
    }

    /// Whether a Captain that works does so on a message of the person's.
    #[must_use]
    pub const fn for_person(&self) -> bool {
        self.for_person
    }

    #[must_use]
    pub fn sees(&self, line: &Line, working: bool) -> bool {
        // One that was stopped gets no answer any more, and says itself that Captain read it.
        line.who == Who::You
            && line.sent != Sent::Stopped
            && self.on.get(&line.turn).is_some_and(|got| *got || working)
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
        let mut on: Vec<_> = placed(&lines, |l| Some(format!("> Quoll: {}", l.text)))
            .into_iter()
            .collect();
        on.sort_unstable();
        on
    }

    /// The product was called Captain when the person put that one there.
    #[test]
    fn a_mark_from_before_the_rename_stays_on_its_message() {
        let lines = [
            line(Who::Captain, "t_1", "Done."),
            line(Who::You, "t_2", "> Captain: Done.\n\n👍"),
        ];
        assert_eq!(on(&lines), [(1, (0, THUMB))]);
    }

    #[test]
    fn only_a_bare_thumb_is_one() {
        for yes in ["👍", " 👍\n", "👍🏽", "👍\u{FE0F}"] {
            assert_eq!(bare(yes), Some(THUMB), "{yes}");
        }
        for no in ["", "👍 好", "👍👍", "ok"] {
            assert_eq!(bare(no), None, "{no}");
        }
        assert_eq!(bare("👀\n"), Some(EYES));
        assert_eq!(
            given("> Quoll: Done.\n\n👍"),
            Some(("> Quoll: Done.", THUMB))
        );
        assert_eq!(given("> Quoll: Done.\n\n👎").map(|g| g.1), Some(DOWN));
        assert_eq!(
            given("> Quoll: Done.\n\n❓\u{FE0F}").map(|g| g.1),
            Some(UNCLEAR)
        );
        for no in ["👍", "> 我: x\n\n👍", "> Quoll: Done.\n\n👍 go"] {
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
            line(Who::You, "t_4", "> Quoll: Done.\n\n👍"),
            line(Who::You, "t_5", "> Quoll: long gone\n\n👍"),
        ];
        assert_eq!(on(&lines), [(2, (0, THUMB)), (5, (4, THUMB))]);
        lines[2].text = "👀".into();
        assert_eq!(on(&lines), [(2, (0, EYES)), (5, (4, THUMB))]);
        lines[2].text = "👍".into();
        lines[5].sent = Sent::Stopped;
        assert_eq!(on(&lines), [(2, (0, THUMB))]);
        lines[6].text = "> Quoll: Done.\n\n👎".into();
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
        assert!(rest.open(101), "sent while Quoll works");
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
        let mut seen: Vec<_> = seen(&page(rows), &Rest::default()).0.into_keys().collect();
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
    fn captain_works_for_the_person_only_on_their_messages() {
        let yes = |rows: &[(&str, &str, &str)]| seen(&page(rows), &Rest::default()).1;
        let ask = ("t_1", "user", "user_text");
        let did = ("t_1", "user", "tool_call");
        let said = ("t_1", "user", "assistant_text");
        let news = ("t_2", "agent", "user_text");
        let news_did = ("t_2", "agent", "tool_call");
        let news_said = ("t_2", "agent", "assistant_text");
        assert!(yes(&[ask]) && yes(&[ask, did]));
        // Words between two commands: it goes on.
        assert!(yes(&[ask, did, said]) && yes(&[ask, did, said, did]));
        // An agent's report, the daemon's errand.
        assert!(!yes(&[news]) && !yes(&[news, news_did]));
        assert!(!yes(&[ask, said, news]) && !yes(&[ask, said, news, news_did]));
        assert!(!yes(&[ask, said, ("t_2", "system", "user_text")]));
        // The report came in the middle of their turn.
        assert!(yes(&[ask, did, news]) && yes(&[ask, did, news, did]));
        assert!(yes(&[ask, said, news, did]), "still on theirs");
        // Written during the work on a report, then behind its answer.
        assert!(yes(&[news, news_did, ask]) && yes(&[news, ask, news_said]));
        assert!(!yes(&[ask, did, ("t_1", "user", "event")]), "stopped");
        assert!(!yes(&[]));
    }

    #[test]
    fn a_turn_from_before_captain_rested_is_not_what_it_works_on() {
        let at = |s: &str| format!("2026-12-25T21:00:{s}Z");
        let row = |turn: &str, kind: &str, s: &str| json!({"turnId": turn, "origin": "user", "kind": kind, "body": "x", "createdAt": at(s)});
        let mut desk = Desk::default();
        let rows = [
            row("t_1", "user_text", "01"),
            row("t_1", "assistant_text", "05"),
        ];
        desk.read(Rc::new(json!({ "items": rows })));
        assert!(
            desk.for_person(),
            "in the middle of it, as far as one can tell"
        );
        // At work again, and the history does not say on what yet.
        let (start, unix) = (Instant::now(), unix_seconds(&at("06")).unwrap());
        desk.observe(true, start, unix);
        desk.observe(false, start + Duration::from_secs(9), unix + 9);
        assert!(!desk.for_person());
    }

    #[test]
    fn taking_back_a_waiting_message_leaves_the_mark_on_the_one_before() {
        let row = |turn: &str, kind: &str, body: &str| json!({"turnId": turn, "origin": "user", "kind": kind, "body": body});
        let mut rows = vec![
            row("t_1", "user_text", "a story"),
            row("t_2", "user_text", "a poem"),
            row("t_2", "event", "recalled m_2 withdrawn"),
        ];
        let on = |rows: &[Value]| -> Vec<String> {
            seen(&json!({"items": rows}), &Rest::default())
                .0
                .into_keys()
                .collect()
        };
        assert_eq!(on(&rows), ["t_1"]);
        rows.push(row("t_1", "event", "interrupted"));
        rows.push(row("t_1", "event", "recalled m_1 stopped"));
        assert!(on(&rows).is_empty());
    }

    #[test]
    fn a_message_captain_took_up_is_marked_until_the_answer() {
        let eyes = |rows: &[(&str, &str, &str)], working| {
            let mut desk = Desk::default();
            desk.read(Rc::new(page(rows)));
            desk.sees(&line(Who::You, "t_1", "x"), working)
        };
        let ask = ("t_1", "user", "user_text");
        let did = ("t_1", "user", "tool_call");
        let said = ("t_1", "user", "assistant_text");
        assert!(eyes(&[ask], true));
        assert!(!eyes(&[ask], false), "not taken yet");
        // Cut off by a restart: still to be answered, also before Captain is back at work.
        assert!(eyes(&[ask, did], false));
        assert!(!eyes(&[ask, did, said], true));
        assert!(!eyes(&[ask, did, said], false));
        // Taken into a later one's answer.
        let next = ("t_2", "user", "user_text");
        let answer = ("t_2", "user", "assistant_text");
        assert!(!eyes(&[ask, did, next, answer], false));
        let mut desk = Desk::default();
        desk.read(Rc::new(page(&[ask, did])));
        let mut stopped = line(Who::You, "t_1", "x");
        stopped.sent = Sent::Stopped;
        assert!(!desk.sees(&stopped, true), "no answer to wait for");
    }

    #[test]
    fn a_message_given_back_after_a_restart_keeps_its_mark() {
        let row = |turn: &str, origin: &str, kind: &str, body: &str| json!({"turnId": turn, "origin": origin, "kind": kind, "body": body});
        let on = |rows: &[Value]| {
            let mut all: Vec<_> = seen(&json!({"items": rows}), &Rest::default())
                .0
                .into_iter()
                .collect();
            all.sort_unstable();
            all
        };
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
            let theirs = [("t_1".to_owned(), true), ("t_2".to_owned(), true)];
            assert_eq!(on(&rows), theirs, "at work on them, not on the later one");
            let note =
                |body: &str| on(&[&rows[..4], &[row("t_r", "system", "event", body)]].concat());
            for still in [
                "Resumed after the daemon restarted",
                "Quoll stopped unexpectedly; starting it again",
                "Checkpoint 1a2b written",
            ] {
                assert_eq!(note(still), theirs, "{still}");
            }
            for over in [
                "interrupted",
                "Quoll stopped (killed)",
                "Quoll kept stopping; not started again",
                "Could not resume Quoll's session (failed, exit 1); the next message starts a fresh one",
            ] {
                assert!(note(over).is_empty(), "{over}");
            }

            rows.push(row("t_r", "system", "assistant_text", "Once upon a time"));
            assert_eq!(on(&rows), [("t_3".to_owned(), false)], "answered there");
        }
    }
}
