//! The conversation with Captain, as the person reads it (#601): what they wrote and what Captain
//! answered, from `captain.history`. Captain's terminal also shows its skill text, the English
//! frames around worker messages and every tool call; those stay in the terminal view.

use crate::store::model::Data;
use crate::{t, tf};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    You,
    Captain,
}

impl Who {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::You => t!("你", "You"),
            Self::Captain => "Captain",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub who: Who,
    pub text: String,
    pub sent: Sent,
    /// The turn it belongs to: an answer has its message's.
    pub turn: String,
}

impl Line {
    /// A message just sent, found in the history: only there does it have its turn.
    #[must_use]
    pub fn same_words(&self, other: &Self) -> bool {
        self.who == other.who && self.text == other.text
    }
}

/// What became of the person's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sent {
    #[default]
    Plain,
    /// The answer to a card: it closed the question, so it is not taken back here.
    Answer,
    /// Captain was stopped on it, but had read it (`captain.recall`: `stopped`).
    Stopped,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    id: String,
    #[serde(default, rename = "turnId")]
    turn: String,
    origin: String,
    kind: String,
    body: String,
}

/// The conversation in `captain.history`'s answer, oldest first, as the daemon sends a page
/// (#633: reversing it put the newest at the top).
/// Something that does not parse reads as no conversation: the terminal view still has it all.
#[must_use]
pub fn lines(history: &Value) -> Vec<Line> {
    let Ok(page) = Page::deserialize(history) else {
        return Vec::new();
    };
    let recalled: HashMap<String, bool> = page
        .items
        .iter()
        .filter(|i| i.kind == "event")
        .filter_map(|i| {
            let (id, outcome) = i.body.strip_prefix("recalled ")?.split_once(' ')?;
            Some((id.to_owned(), outcome == "stopped"))
        })
        .collect();
    page.items
        .into_iter()
        .filter_map(|i| {
            let recalled = recalled.get(&i.id).copied();
            // Taken back before Captain read it: it was never said.
            if recalled == Some(false) {
                return None;
            }
            let who = match (i.origin.as_str(), i.kind.as_str()) {
                // Only the person's own words: workers and the daemon write to Captain too.
                ("user", "user_text") => Who::You,
                // Its prompt has Captain answer a status notice it need not act on with a bare
                // "ok" (to end the turn); that says nothing to the person (Mac mini 12/21).
                (o, "assistant_text") if o != "user" && is_bare_ok(&i.body) => return None,
                // Captain's answers, also to a worker's news: that is what it tells the person.
                (_, "assistant_text") => Who::Captain,
                _ => return None,
            };
            let text = answer_line(i.body.trim());
            let sent = if recalled.is_some() {
                Sent::Stopped
            } else if who == Who::You && text != i.body.trim() {
                Sent::Answer
            } else {
                Sent::Plain
            };
            (!text.is_empty()).then_some(Line {
                who,
                text,
                sent,
                turn: i.turn,
            })
        })
        .collect()
}

/// The message the person can take back: their newest, while Captain works and has not answered
/// it. The answer to an earlier message can come below one that waits in Captain's queue.
#[must_use]
pub fn recallable(shown: &[&Line], working: bool) -> Option<usize> {
    let i = shown.iter().rposition(|l| l.who == Who::You)?;
    let (before, rest) = shown.split_at(i);
    let (message, after) = rest.split_first()?;
    let earlier = |l: &Line| before.iter().any(|b| b.who == Who::You && b.turn == l.turn);
    let waiting = after.iter().all(|l| earlier(l));
    (working && waiting && message.sent == Sent::Plain).then_some(i)
}

fn is_bare_ok(body: &str) -> bool {
    let t = body.trim().trim_end_matches(['.', '。', '!', '！']);
    t.eq_ignore_ascii_case("ok") || t == "好" // lang: as-is
}

/// The daemon hands the person's click on a Captain ask to Captain as "Answer to your question
/// a_…:\n<answer>" (English, for Claude). In the chat it reads as the person's own short reply
/// (Mac mini 12/21: an English id line in a Chinese chat).
fn answer_line(body: &str) -> String {
    let answer = body
        .strip_prefix("Answer to your question ")
        .and_then(|rest| rest.split_once(":\n"))
        .filter(|(id, _)| id.starts_with("a_") && !id.contains(char::is_whitespace))
        .map(|(_, answer)| answer.trim());
    match answer {
        Some(a) => tf!("回答你的问题：{}", "Answer to your question: {}", a),
        None => body.to_owned(),
    }
}

/// Whether Captain is working on an answer, shown as its empty bubble with a spinner (Luke 12/21). A terminal Captain says so itself (OSC 7501
/// `working`, protocol 1.27.0); a headless one has queued or running turns. `just_sent` covers
/// the moment between the person's Enter and Claude's first report (a stale `done` from the last
/// turn is still there then). A Captain blocked on the
/// person is not thinking: a card says what it waits for.
#[must_use]
pub fn thinking(d: &Data, just_sent: bool) -> bool {
    let run = d
        .runs
        .values()
        .find(|r| r.role == "captain" && r.ended_at.is_none());
    match run.and_then(|r| r.agent_status.as_deref()) {
        Some("working") => return true,
        Some("blocked" | "error") => return false,
        _ => {}
    }
    let headless_busy = d.captain.as_ref().is_some_and(|c| {
        c.mode == "headless"
            && (c.pending_turns > 0
                || c.run
                    .as_ref()
                    .is_some_and(|r| matches!(r.state.as_str(), "working" | "starting")))
    });
    headless_busy || just_sent
}

/// Whether Captain reports working right now, which ends the `just_sent` stretch.
#[must_use]
pub fn reports_working(d: &Data) -> bool {
    d.runs.values().any(|r| {
        r.role == "captain" && r.ended_at.is_none() && r.agent_status.as_deref() == Some("working")
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_persons_words_and_captains_answers_show_oldest_first() {
        let item = |origin: &str, kind: &str, body: &str| {
            json!({"id": "m_1", "runId": "r_1", "turnId": "t", "origin": origin, "kind": kind,
                   "body": body, "ok": null, "createdAt": "2026-12-20T00:00:00Z"})
        };
        let page = json!({"nextCursor": null, "items": [
            item("user", "user_text", "  你好  "),
            item("system", "event", "checkpoint"),
            item("user", "assistant_text", "我是 Captain，负责拆任务。"),
            item("user", "tool_call", "Bash: capi task list"),
            item("agent", "user_text", "Another Claude session sent a message: [agent] Run r_1 ended"),
            item("agent", "assistant_text", "好的，我去看一下 worker 的结果。"),
            item("user", "user_text", "Answer to your question a_01a2:\nPython"),
            item("agent", "assistant_text", "ok"),
            item("system", "assistant_text", " OK. "),
            item("user", "assistant_text", "ok"),
        ]});
        let got: Vec<(Who, String)> = lines(&page).into_iter().map(|l| (l.who, l.text)).collect();
        assert_eq!(
            got,
            vec![
                (Who::You, "你好".to_owned()),
                (Who::Captain, "我是 Captain，负责拆任务。".to_owned()),
                (Who::Captain, "好的，我去看一下 worker 的结果。".to_owned()),
                (Who::You, "回答你的问题：Python".to_owned()),
                (Who::Captain, "ok".to_owned()),
            ]
        );
        assert!(lines(&json!({"oops": 1})).is_empty());
    }

    #[test]
    fn a_message_taken_back_goes_and_a_stopped_one_says_so() {
        let row = |id: &str, kind: &str, body: &str| json!({"id": id, "origin": "user", "kind": kind, "body": body});
        let mut items = vec![
            row("m_1", "user_text", "one"),
            row("m_2", "user_text", "two"),
        ];
        let read = |items: &[Value]| lines(&json!({"items": items}));
        let can = |ls: &[Line], working| recallable(&ls.iter().collect::<Vec<_>>(), working);
        let ls = read(&items);
        assert_eq!((can(&ls, true), can(&ls, false)), (Some(1), None));
        items.push(row("m_3", "event", "recalled m_2 withdrawn"));
        let ls = read(&items);
        assert_eq!((ls.len(), can(&ls, true)), (1, Some(0)));
        items.push(row("m_4", "event", "recalled m_1 stopped"));
        let ls = read(&items);
        assert_eq!((ls[0].sent, can(&ls, true)), (Sent::Stopped, None));
        let ls = read(&[
            row("m_1", "user_text", "one"),
            row("m_2", "assistant_text", "done"),
        ]);
        assert_eq!(can(&ls, true), None);
        // Two waits while Captain answers one: that answer comes below it.
        let turn = |t: &str, kind: &str, body: &str| json!({"id": body, "turnId": t, "origin": "user", "kind": kind, "body": body});
        let mut items = vec![
            turn("t_1", "user_text", "one"),
            turn("t_2", "user_text", "two"),
            turn("t_1", "assistant_text", "done one"),
        ];
        assert_eq!(can(&read(&items), true), Some(1));
        items.push(turn("t_2", "assistant_text", "done two"));
        assert_eq!(can(&read(&items), true), None);
        let ls = read(&[row("m_1", "user_text", "Answer to your question a_1:\nyes")]);
        assert_eq!(can(&ls, true), None);
    }

    fn data(status: Option<&str>) -> Data {
        let mut d = Data::default();
        d.runs.insert(
            "r_c".into(),
            crate::store::model::Run {
                id: "r_c".into(),
                role: "captain".into(),
                state: "running".into(),
                agent_status: status.map(Into::into),
                ..Default::default()
            },
        );
        d
    }

    #[test]
    fn captain_thinks_while_it_works_or_right_after_a_message() {
        assert!(thinking(&data(Some("working")), false));
        assert!(reports_working(&data(Some("working"))));
        assert!(!thinking(&data(Some("done")), false));
        assert!(!thinking(&data(Some("idle")), false));
        assert!(!thinking(&data(None), false));
        // Enter pressed; Claude still shows the last turn's `done`.
        assert!(thinking(&data(Some("done")), true));
        assert!(!reports_working(&data(Some("done"))));
        // Waiting on the person is not thinking.
        assert!(!thinking(&data(Some("blocked")), true));
        // No live Captain yet: the first message starts one.
        assert!(thinking(&Data::default(), true));
        // A headless Captain with a queued turn.
        let d = Data {
            captain: Some(crate::store::model::Captain {
                mode: "headless".into(),
                pending_turns: 1,
                ..Default::default()
            }),
            ..Data::default()
        };
        assert!(thinking(&d, false));
    }
}
