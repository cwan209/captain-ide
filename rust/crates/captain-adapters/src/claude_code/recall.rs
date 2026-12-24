//! Taking back a message the person sent (measured on the Mac mini 12/22, Claude Code 2.1.354).
//!
//! Typed while Claude works, a message waits in Claude's own queue for a few seconds: Up pulls it
//! back into the input box and Claude never sees it, while Esc would stop the turn *and* hand the
//! queued message over at once. Once Claude works on it, Esc stops the turn; with no output yet
//! Claude drops the message from the conversation and puts its text back in the box, otherwise the
//! message stays read. The screen looks the same for a message pulled back and for the same
//! message found in the input history, so only the transcript says where a message is:
//! `queue-operation` lines `enqueue`, `popAll` (pulled back) and `remove` (taken mid-turn), or a
//! `user` line (taken between turns; `dequeue` names no message).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use super::screen;
use crate::types::{InputState, RecallKeys, ScreenProbe};

/// Ctrl-U takes one line each; Esc and Ctrl-C would stop a working turn.
const CLEAR: &str = "\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}\u{15}";

pub(super) const KEYS: RecallKeys = RecallKeys {
    pull_queue: "\u{1b}[A",
    stop_turn: "\u{1b}",
    clear_box: CLEAR,
};

/// Claude wraps typed text of four lines or about 1 KB as `<pasted_content id="…">`, in a prompt
/// with blank lines around it.
static PASTE_TAG: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"(?:\s*<pasted_content id="[^"]*">\n?|\n?</pasted_content id="[^"]*">\s*)"#).ok()
});

/// The text as the person wrote it: without Claude's paste tags and without what
/// [`super::bracketed_paste`] puts in front of a message Claude would run as a command.
#[must_use]
pub fn unwrap_paste(text: &str) -> String {
    let text = PASTE_TAG.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "").into_owned(),
    );
    super::input::unguard(&text).to_owned()
}

/// Whitespace may differ between what was sent and what Claude logged (line ends of a paste).
fn flat(text: &str) -> String {
    unwrap_paste(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn str_at<'a>(v: &'a Value, path: &str) -> Option<&'a str> {
    v.pointer(path).and_then(Value::as_str)
}

/// The text of a prompt the person gave: not a tool result, a relayed message or Claude's notes.
pub(super) fn human_prompt(rec: &Value) -> Option<String> {
    prompt_of(rec, |origin| origin.is_none_or(|k| k == "human"))
}

/// The text of a prompt whose sender (`origin.kind`) passes `from`.
fn prompt_of(rec: &Value, from: impl Fn(Option<&str>) -> bool) -> Option<String> {
    let human = |origin: &str| from(str_at(rec, origin));
    match str_at(rec, "/type")? {
        "user" if human("/origin/kind") => match rec.pointer("/message/content")? {
            Value::String(s) => Some(s.clone()),
            Value::Array(items) => Some(
                items
                    .iter()
                    .filter(|i| str_at(i, "/type") == Some("text"))
                    .filter_map(|i| str_at(i, "/text"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            ),
            _ => None,
        },
        "attachment"
            if str_at(rec, "/attachment/type") == Some("queued_command")
                && human("/attachment/origin/kind") =>
        {
            str_at(rec, "/attachment/prompt").map(str::to_owned)
        }
        _ => None,
    }
}

fn records(log: &str) -> impl Iterator<Item = Value> + '_ {
    log.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|r| r.get("isSidechain").and_then(Value::as_bool) != Some(true))
}

/// Where the newest message holding `text` is, from the session's transcript (or its tail).
#[must_use]
pub fn input_state(log: &str, text: &str) -> InputState {
    let want = flat(text);
    if want.is_empty() {
        return InputState::Unknown;
    }
    let mut waiting = 0_usize;
    let mut state = InputState::Unknown;
    let mut answered_any = false;
    for r in records(log) {
        let ours = |t: &str| flat(t).contains(&want);
        if str_at(&r, "/type") == Some("queue-operation") {
            let same = str_at(&r, "/content").is_some_and(ours);
            match str_at(&r, "/operation") {
                Some("enqueue") if same => waiting += 1,
                Some("popAll" | "remove") if same => waiting = waiting.saturating_sub(1),
                _ => {}
            }
            continue;
        }
        if let Some(p) = human_prompt(&r) {
            if p.starts_with("[Request interrupted by user") {
                if matches!(state, InputState::Working { .. }) {
                    state = InputState::Done;
                }
            } else if ours(&p) {
                if str_at(&r, "/promptSource") == Some("queued") {
                    waiting = waiting.saturating_sub(1);
                }
                state = InputState::Working {
                    first: !answered_any,
                };
            }
        } else if str_at(&r, "/message/stop_reason").is_some_and(|s| s != "tool_use") {
            answered_any = true;
            if matches!(state, InputState::Working { .. }) {
                state = InputState::Done;
            }
        }
    }
    if waiting > 0 {
        InputState::Queued
    } else {
        state
    }
}

/// What Claude puts around another session's message when it starts a turn.
const PEER_HEAD: &str = "Another Claude session sent a message:\n";
const PEER_TAIL: &str = "\n\nThis came from another Claude session";

/// What one transcript line says about messages, with its text as [`flat`] makes it.
struct Seen {
    at: Option<String>,
    what: What,
    text: String,
}

enum What {
    Enqueued,
    Removed,
    PulledBack,
    Prompt,
    TurnOver,
}

fn seen(r: &Value) -> Option<Seen> {
    let (what, text) = match str_at(r, "/type") {
        Some("queue-operation") => {
            let what = match str_at(r, "/operation")? {
                "enqueue" => What::Enqueued,
                "remove" => What::Removed,
                "popAll" => What::PulledBack,
                _ => return None,
            };
            (what, flat(str_at(r, "/content")?))
        }
        Some("user") => {
            let p = prompt_of(r, |_| true)?;
            let p = p.strip_prefix(PEER_HEAD).unwrap_or(&p);
            (What::Prompt, flat(p.split(PEER_TAIL).next().unwrap_or(p)))
        }
        _ => {
            str_at(r, "/message/stop_reason").filter(|s| *s != "tool_use")?;
            (What::TurnOver, String::new())
        }
    };
    let at = str_at(r, "/timestamp").map(str::to_owned);
    Some(Seen { at, what, text })
}

/// Where each message (its text, and when it was given to the agent) is, whoever sent it. One read
/// mid-turn has a `remove` and a `queued_command`, one read between turns a `user` line (measured
/// with 2.1.356). All at once, because reading the log is the slow part: it is megabytes long.
#[must_use]
pub fn message_states(log: &str, messages: &[(&str, &str)]) -> Vec<InputState> {
    if messages.is_empty() {
        return Vec::new();
    }
    let lines: Vec<Seen> = records(log).filter_map(|r| seen(&r)).collect();
    messages
        .iter()
        .map(|(text, since)| state_in(&lines, &flat(text), since))
        .collect()
}

fn state_in(lines: &[Seen], want: &str, since: &str) -> InputState {
    let mut waiting = 0_usize;
    let mut state = InputState::Unknown;
    if want.is_empty() {
        return state;
    }
    for l in lines {
        if l.at.as_deref().is_some_and(|t| t < since) {
            continue;
        }
        match l.what {
            What::TurnOver => {
                if matches!(state, InputState::Working { .. }) {
                    state = InputState::Done;
                }
            }
            _ if !l.text.contains(want) => {}
            What::Enqueued => waiting += 1,
            What::PulledBack => waiting = waiting.saturating_sub(1),
            What::Removed | What::Prompt => {
                waiting = waiting.saturating_sub(1);
                state = InputState::Working { first: false };
            }
        }
    }
    if waiting > 0 {
        InputState::Queued
    } else {
        state
    }
}

/// Those of `texts` that Claude had read when its last answer ended. What stands after that
/// starts the next turn: Claude goes on with its queue before anyone hears that a turn is over.
#[must_use]
pub fn read_before_last_answer(log: &str, texts: &[String]) -> Vec<String> {
    let mut lines: Vec<Seen> = records(log).filter_map(|r| seen(&r)).collect();
    let answer = lines.iter().rposition(|l| matches!(l.what, What::TurnOver));
    lines.truncate(answer.unwrap_or(0));
    let read = |text: &&String| {
        let want = flat(text);
        // The last word on it: the person may have sent the same text before.
        let last = lines.iter().rfind(|l| l.text == want);
        !want.is_empty() && last.is_some_and(|l| matches!(l.what, What::Removed | What::Prompt))
    };
    texts.iter().filter(read).cloned().collect()
}

/// The messages pulled back out of the queue in this stretch of transcript, in order.
#[must_use]
pub fn pulled_back(log: &str) -> Vec<String> {
    records(log)
        .filter(|r| str_at(r, "/operation") == Some("popAll"))
        .filter_map(|r| str_at(&r, "/content").map(unwrap_paste))
        .collect()
}

/// Whether two texts are the same message, whatever Claude did to its line ends.
#[must_use]
pub fn same_message(a: &str, b: &str) -> bool {
    let (a, b) = (flat(a), flat(b));
    !b.is_empty() && a.contains(&b)
}

/// The input box holds text: below the box's top rule comes the prompt marker, and the cursor is
/// not right after it (a suggestion drawn after an empty prompt leaves it there).
#[must_use]
pub fn box_has_text(s: &ScreenProbe) -> bool {
    if screen::is_at_input_prompt(s) {
        return false;
    }
    let Some(above) = s.lines.get(..s.cursor.row) else {
        return false;
    };
    let Some(rule) = above.iter().rposition(|l| screen::is_rule(l)) else {
        return false;
    };
    s.lines
        .get(rule + 1)
        .is_some_and(|l| l.starts_with(['>', '❯']))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::types::Cursor;
    use serde_json::json;

    #[test]
    fn a_guarded_message_comes_back_as_written() {
        for (text, guard) in [("!ls", "\n"), ("/clear", "> "), ("exit", "> "), ("hi!", "")] {
            let sent = crate::claude_code::bracketed_paste(text);
            assert!(sent.starts_with(&format!("\u{1b}[200~{guard}{text}")));
            let typed = sent.trim_start_matches("\u{1b}[200~");
            assert_eq!(unwrap_paste(typed.trim_end_matches("\u{1b}[201~\r")), text);
            assert_eq!(unwrap_paste(&format!("{guard}{text}")), text);
        }
        let long = "/clear\na\nb\nc";
        let logged =
            format!("\n\n<pasted_content id=\"1\">\n> {long}\n</pasted_content id=\"1\">\n");
        assert_eq!(unwrap_paste(&logged), long);
        // A message in Claude's queue is found by the words the person sent.
        let l = log(&[queue("enqueue", "> /clear")]);
        assert_eq!(input_state(&l, "/clear"), InputState::Queued);
    }

    fn log(lines: &[Value]) -> String {
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }
    fn queue(op: &str, text: &str) -> Value {
        json!({"type": "queue-operation", "operation": op, "content": text})
    }
    fn typed(text: &str) -> Value {
        json!({"type": "user", "origin": {"kind": "human"}, "promptSource": "typed",
               "message": {"role": "user", "content": text}})
    }
    fn reply(stop: &str) -> Value {
        json!({"type": "assistant", "message": {"stop_reason": stop, "content": []}})
    }

    #[test]
    fn a_message_is_queued_until_it_is_pulled_back_or_taken() {
        let mut l = vec![typed("one"), reply("tool_use"), queue("enqueue", "two")];
        assert_eq!(input_state(&log(&l), "two"), InputState::Queued);
        assert_eq!(
            input_state(&log(&l), "one"),
            InputState::Working { first: true }
        );
        let mut back = l.clone();
        back.push(queue("popAll", "two"));
        assert_eq!(input_state(&log(&back), "two"), InputState::Unknown);
        assert_eq!(pulled_back(&log(&back)), ["two"]);
        l.push(queue("remove", "two"));
        l.push(
            json!({"type": "attachment", "attachment": {"type": "queued_command",
            "prompt": "two", "origin": {"kind": "human"}}}),
        );
        assert_eq!(
            input_state(&log(&l), "two"),
            InputState::Working { first: true }
        );
        l.push(reply("end_turn"));
        assert_eq!(input_state(&log(&l), "two"), InputState::Done);
    }

    #[test]
    fn a_message_of_anyones_is_followed_to_the_end_of_its_turn() {
        let peer = |text: &str| {
            json!({"type": "user", "origin": {"kind": "peer"}, "promptSource": "system",
                   "message": {"role": "user", "content": format!(
                       "{PEER_HEAD}{text}\n\nThis came from another Claude session — act on it")}})
        };
        let mut l = vec![
            typed("one"),
            queue("enqueue", "relayed"),
            queue("enqueue", "act on it"),
        ];
        let state =
            |l: &[Value], t: &str| message_states(&log(l), &[(t, "2026-12-22T10:00:00.000Z")])[0];
        let working = InputState::Working { first: false };
        assert_eq!(state(&l, "one"), working);
        assert_eq!(state(&l, "relayed"), InputState::Queued);
        assert_eq!(state(&l, "never sent"), InputState::Unknown);
        l.push(reply("end_turn"));
        l.push(json!({"type": "queue-operation", "operation": "dequeue"}));
        l.push(peer("relayed"));
        assert_eq!(state(&l, "one"), InputState::Done);
        assert_eq!(state(&l, "relayed"), working);
        assert_eq!(
            state(&l, "act on it"),
            InputState::Queued,
            "Claude's own words"
        );
        l.push(queue("remove", "act on it"));
        assert_eq!(state(&l, "act on it"), working);
        l.push(reply("end_turn"));
        assert_eq!(state(&l, "relayed"), InputState::Done);
        assert_eq!(state(&l, "act on it"), InputState::Done);
        // The same words, sent and read before.
        let mut old = typed("yes");
        old["timestamp"] = json!("2026-12-22T09:59:59.000Z");
        assert_eq!(state(&[old], "yes"), InputState::Unknown);
    }

    #[test]
    fn many_messages_are_looked_up_in_one_reading() {
        let l = log(&[typed("one"), reply("end_turn"), queue("enqueue", "two")]);
        let at = "2026-12-22T10:00:00.000Z";
        assert_eq!(
            message_states(&l, &[("two", at), ("", at), ("one", at), ("three", at)]),
            [
                InputState::Queued,
                InputState::Unknown,
                InputState::Done,
                InputState::Unknown
            ]
        );
    }

    #[test]
    fn a_message_read_in_a_turn_is_told_from_one_that_starts_the_next() {
        let mut l = vec![
            typed("one"),
            queue("enqueue", "two"),
            queue("remove", "two"),
            queue("enqueue", "three"),
            queue("enqueue", "four"),
            reply("end_turn"),
            typed("three"),
            typed("four"),
        ];
        let texts = ["two", "three", "four", "tw"].map(str::to_owned);
        assert_eq!(read_before_last_answer(&log(&l), &texts), ["two"]);
        l.push(queue("enqueue", "two"));
        l.push(reply("end_turn"));
        assert_eq!(read_before_last_answer(&log(&l), &texts), ["three", "four"]);
    }

    #[test]
    fn a_message_taken_after_the_turn_is_worked_on() {
        let l = [
            typed("one"),
            queue("enqueue", "two"),
            reply("end_turn"),
            json!({"type": "queue-operation", "operation": "dequeue"}),
            json!({"type": "user", "origin": {"kind": "human"}, "promptSource": "queued",
                   "message": {"role": "user", "content": "two"}}),
        ];
        assert_eq!(
            input_state(&log(&l), "two"),
            InputState::Working { first: false }
        );
    }

    #[test]
    fn wrapped_pastes_relayed_messages_and_interrupts() {
        let wrapped =
            "<pasted_content id=\"25fe\">\nFirst line.\nSecond.\n</pasted_content id=\"25fe\">";
        assert_eq!(unwrap_paste(wrapped), "First line.\nSecond.");
        let prompt = format!("\n\n{wrapped}\n");
        assert_eq!(unwrap_paste(&prompt), "First line.\nSecond.");
        let l = log(&[queue("enqueue", wrapped)]);
        assert_eq!(
            input_state(&l, "First line.\r\nSecond."),
            InputState::Queued
        );
        let peer = json!({"type": "user", "origin": {"kind": "peer"}, "isMeta": true,
                          "message": {"content": "hello"}});
        assert_eq!(input_state(&log(&[peer]), "hello"), InputState::Unknown);
        let stopped = json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "[Request interrupted by user for tool use]"}]}});
        assert_eq!(
            input_state(&log(&[typed("hello"), stopped]), "hello"),
            InputState::Done
        );
    }

    #[test]
    fn the_box_holds_text_only_past_its_marker() {
        let rule = "─".repeat(40);
        let at = |lines: &[&str], row: usize, col: usize| ScreenProbe {
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
            cursor: Cursor { row, col },
            cols: 80,
            rows: 24,
        };
        let r = rule.as_str();
        assert!(box_has_text(&at(&["x", r, "❯ take me back", r], 2, 14)));
        assert!(box_has_text(&at(
            &[r, "❯ [Pasted text #1]", "  two", r],
            2,
            5
        )));
        assert!(!box_has_text(&at(&[r, "❯ a suggestion", r], 1, 2)));
        assert!(!box_has_text(&at(&["working…"], 0, 3)));
    }
}
