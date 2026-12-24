//! The conversation with Captain, as the person reads it (#601): what they wrote and what Captain
//! answered, from `captain.history`. Captain's terminal also shows its skill text, the English
//! frames around worker messages and every tool call; those stay in the terminal view.

use super::quiet::Quiet;
use crate::store::model::Data;
use crate::{t, tf};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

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
            Self::Captain => "Quoll",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub who: Who,
    pub text: String,
    /// When it was written, seconds since 1970; none while the person's own message is on its
    /// way to the history.
    pub at: Option<i64>,
    pub sent: Sent,
    /// The turn it belongs to: an answer has its message's.
    pub turn: String,
}

/// Pasted text as it can be typed into Captain's terminal. The daemon drops control characters:
/// lines that end in `\r` (Excel) ran together there, and the message showed twice, for the history
/// had other words than were sent.
#[must_use]
pub fn plain(text: &str) -> String {
    let lines = text.replace("\r\n", "\n").replace('\r', "\n");
    lines.replace(|c: char| c.is_control() && !matches!(c, '\n' | '\t'), "")
}

impl Line {
    /// A message just sent, found in the history: only there does it have its turn and time.
    #[must_use]
    pub fn same_words(&self, other: &Self) -> bool {
        self.who == other.who && self.text == other.text
    }

    /// The same message in two reads of the history, whatever became of it in between.
    #[must_use]
    pub fn same_message(&self, other: &Self) -> bool {
        self.turn == other.turn && self.at == other.at && self.same_words(other)
    }
}

/// `09:02` today, `12月20日 09:02` / `Dec 20 09:02` on another day, with the year when it is not
/// this one. Local time.
#[must_use]
pub fn stamp(at: i64, now: i64) -> String {
    let tz = jiff::tz::TimeZone::system();
    let (Ok(at), Ok(now)) = (
        jiff::Timestamp::from_second(at),
        jiff::Timestamp::from_second(now),
    ) else {
        return String::new();
    };
    stamp_in(
        &at.to_zoned_datetime(tz.clone()),
        &now.to_zoned_datetime(tz),
    )
}

/// The whole local date and time, for hovering a message's time: `2026-12-21 09:02:10`.
#[must_use]
pub fn full_stamp(at: i64) -> String {
    jiff::Timestamp::from_second(at).map_or_else(
        |_| String::new(),
        |t| full_in(&t.to_zoned_datetime(jiff::tz::TimeZone::system())),
    )
}

fn full_in(at: &jiff::ZonedDateTime) -> String {
    at.strftime("%Y-%m-%d %H:%M:%S").to_string()
}

fn stamp_in(at: &jiff::ZonedDateTime, now: &jiff::ZonedDateTime) -> String {
    let time = at.strftime("%H:%M").to_string();
    if at.date() == now.date() {
        return time;
    }
    let english = crate::ui::language::english();
    let day = match (at.year() == now.year(), english) {
        (true, true) => at.strftime("%b %-d").to_string(),
        (true, false) => format!("{}月{}日", at.month(), at.day()), // lang: as-is (the English twin is the strftime arm)
        (false, true) => at.strftime("%b %-d %Y").to_string(),
        (false, false) => format!("{}年{}月{}日", at.year(), at.month(), at.day()), // lang: as-is
    };
    format!("{day} {time}")
}

/// What became of the person's message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sent {
    #[default]
    Plain,
    /// The answer to a card: it closed the question, so it is not taken back here.
    Answer,
    /// Captain was stopped on it, but had read it: from the chat (`captain.recall`: `stopped`) or
    /// with Esc in its terminal (C18, Mac mini 12/22).
    Stopped,
}

#[derive(Deserialize)]
pub(super) struct Page {
    pub(super) items: Vec<Item>,
}

#[derive(Deserialize)]
pub(super) struct Item {
    #[serde(default)]
    id: String,
    pub(super) origin: String,
    pub(super) kind: String,
    pub(super) body: String,
    #[serde(rename = "createdAt", default)]
    pub(super) created_at: String,
    #[serde(default, rename = "turnId")]
    pub(super) turn_id: String,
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
    // `capi captain say --pr-list`: each list of PRs takes the place of the one before.
    let replaced: HashSet<String> = page
        .items
        .iter()
        .filter(|i| i.kind == "event")
        .filter_map(|i| i.body.strip_prefix("pr-list ")?.split(' ').nth(1))
        .map(str::to_owned)
        .collect();
    // Each message has its own turn, so this names the one Captain was on.
    let interrupted: HashSet<String> = page
        .items
        .iter()
        .filter(|i| i.kind == "event" && i.body == "interrupted" && !i.turn_id.is_empty())
        .map(|i| i.turn_id.clone())
        .collect();
    let quiet = Quiet::read(&page.items);
    page.items
        .into_iter()
        .filter_map(|i| {
            let recalled = recalled.get(&i.id).copied();
            // Taken back before Captain read it: it was never said.
            if recalled == Some(false) || replaced.contains(&i.id) {
                return None;
            }
            let (who, body) = match (i.origin.as_str(), i.kind.as_str()) {
                // Only the person's own words: workers and the daemon write to Captain too.
                ("user", "user_text") => (Who::You, i.body.trim()),
                // Captain's answers, also to a worker's news when they say something.
                (_, "assistant_text") => (Who::Captain, quiet.shown(&i)?),
                _ => return None,
            };
            let text = answer_line(body);
            let stopped = who == Who::You && interrupted.contains(&i.turn_id);
            let sent = if recalled.is_some() || stopped {
                Sent::Stopped
            } else if who == Who::You && text != body {
                Sent::Answer
            } else {
                Sent::Plain
            };
            (!text.is_empty()).then_some(Line {
                who,
                text,
                at: crate::store::model::unix_seconds(&i.created_at),
                sent,
                turn: i.turn_id,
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

/// The last thing Captain did in the turn it is in: its newest tool call after the newest words of
/// either side. `None` when it has done nothing since.
#[must_use]
pub fn last_step(history: &Value) -> Option<String> {
    let page = Page::deserialize(history).ok()?;
    let last = page.items.iter().rfind(|i| {
        matches!(
            i.kind.as_str(),
            "user_text" | "assistant_text" | "tool_call"
        )
    })?;
    let body = last.body.lines().next()?.trim();
    // What it just said stands in the bubble above already.
    let shows = last.kind == "tool_call" && !body.is_empty() && !body.contains("capi captain say");
    shows.then(|| in_words(&short_step(body)))
}

/// What stands in Captain's empty bubble. A bare "Thinking…" for minutes read as stuck (Luke
/// 12/22: "跑了几分钟像卡住了一样"), so it says how long.
#[must_use]
pub fn thinking_text(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s < 5 {
        return t!("在想…", "Thinking…").to_owned();
    }
    let time = if s < 60 {
        tf!("{} 秒", "{}s", s)
    } else {
        tf!("{} 分 {} 秒", "{}m {}s", s / 60, s % 60)
    };
    tf!("在想… {}", "Thinking… {}", time)
}

/// After two minutes, where to see more: a line of its own, for the narrow panel cut a wrapped one
/// in half (Mac mini 12/22).
#[must_use]
pub fn thinking_hint(elapsed: Duration) -> Option<&'static str> {
    (elapsed.as_secs() >= 120).then(|| t!("细节在「终端」里", "Details under “Terminal”"))
}

/// A step with its long paths cut to the last two parts: cut at the end instead, 45 different
/// files all read `Read: /Users/…/workspace/n…` (Mac mini 12/22).
fn short_step(step: &str) -> String {
    step.split(' ')
        .map(|w| {
            let parts: Vec<&str> = w.split('/').collect();
            match parts.as_slice() {
                [first, .., dir, file] if parts.len() > 3 && matches!(*first, "" | "~") => {
                    format!("…/{dir}/{file}")
                }
                _ => w.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A tool call as the person would say it: `Bash: capi whoami --json` is Captain looking at its own
/// tasks, and the tools' names are Claude's.
fn in_words(step: &str) -> String {
    let Some((tool, what)) = step.split_once(": ") else {
        return step.to_owned();
    };
    if let Some(capi) = what.strip_prefix("capi ").filter(|_| tool == "Bash") {
        let mut words = capi.split_whitespace();
        return match (words.next(), words.next()) {
            (Some("task"), Some("create" | "new" | "add")) => t!("建任务", "created a task"),
            (Some("task"), Some("update" | "set" | "move")) => t!("改任务", "changed a task"),
            (Some("plan"), Some("show" | "get")) => t!("看计划", "read the plan"),
            (Some("plan"), _) => t!("改计划", "worked on the plan"),
            (Some("wiki" | "artifact"), _) => t!("查资料库", "looked in the library"),
            _ => t!("查看任务情况", "looked at the tasks"),
        }
        .to_owned();
    }
    match tool {
        "Bash" => tf!("运行 {what}", "ran {what}"),
        "Read" => tf!("读 {what}", "read {what}"),
        "Edit" | "Write" => tf!("改 {what}", "edited {what}"),
        "Grep" | "Glob" => tf!("搜索 {what}", "searched for {what}"),
        "WebFetch" | "WebSearch" => tf!("上网查 {what}", "looked up {what}"),
        _ => step.to_owned(),
    }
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
    let Some(answer) = answer else {
        return body.to_owned();
    };
    // Since 12/22 the daemon quotes the question on the first line: the card is gone by now, so
    // the quote is what says what this answers.
    match answer.split_once('\n') {
        Some((asked, a)) if asked.starts_with("> ") => {
            format!("{}\n\n{}", super::card_quote::in_words(asked), a.trim())
        }
        _ => tf!("回答你的问题：{}", "Answer to your question: {}", answer),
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

/// Whether Captain has nothing to do: not at work, and not held in the middle of it by a card.
#[must_use]
pub fn rests(d: &Data) -> bool {
    let blocked = |r: &crate::store::model::Run| {
        r.role == "captain" && r.ended_at.is_none() && r.agent_status.as_deref() == Some("blocked")
    };
    !thinking(d, false) && !d.runs.values().any(blocked)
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
    fn pasted_text_keeps_its_lines_and_loses_its_controls() {
        assert_eq!(plain("a\r\nb\tc\rd\n"), "a\nb\tc\nd\n");
        assert_eq!(plain("\u{1b}[31mred\u{7}"), "[31mred");
    }

    #[test]
    fn a_stamp_says_the_time_and_the_day_only_when_it_is_not_today() {
        let at = |s: &str| {
            s.parse::<jiff::Timestamp>().map_or_else(
                |e| panic!("{e}"),
                |t| t.to_zoned_datetime(jiff::tz::TimeZone::UTC),
            )
        };
        let now = at("2026-12-21T23:40:00Z");
        crate::ui::language::set_for_this_thread(Some(false));
        assert_eq!(stamp_in(&at("2026-12-21T09:02:10Z"), &now), "09:02");
        assert_eq!(
            stamp_in(&at("2026-12-20T18:30:00Z"), &now),
            "12月20日 18:30"
        );
        assert_eq!(
            stamp_in(&at("2025-12-31T08:00:00Z"), &now),
            "2025年12月31日 08:00"
        );
        crate::ui::language::set_for_this_thread(Some(true));
        assert_eq!(stamp_in(&at("2026-12-20T18:30:00Z"), &now), "Dec 20 18:30");
        assert_eq!(
            stamp_in(&at("2025-12-31T08:00:00Z"), &now),
            "Dec 31 2025 08:00"
        );
        assert_eq!(full_in(&at("2026-12-21T09:02:10Z")), "2026-12-21 09:02:10");
        crate::ui::language::set_for_this_thread(None);
    }

    #[test]
    fn only_the_persons_words_and_captains_answers_show_oldest_first() {
        let item = |origin: &str, kind: &str, body: &str| {
            json!({"id": "m_1", "runId": "r_1", "turnId": "t", "origin": origin, "kind": kind,
                   "body": body, "ok": null, "createdAt": "2026-12-20T00:00:00Z"})
        };
        let page = json!({"nextCursor": null, "items": [
            item("user", "user_text", "  你好  "),
            item("system", "event", "checkpoint"),
            item("user", "assistant_text", "我是 Quoll，负责拆任务。"),
            item("user", "tool_call", "Bash: capi task list"),
            item("agent", "user_text", "Another Claude session sent a message: [agent] Run r_1 ended"),
            item("agent", "assistant_text", "好的，我去看一下 worker 的结果。"),
            item("user", "user_text", "Answer to your question a_01a2:\nPython"),
            item("user", "user_text", "Answer to your question a_01a3:\n> Which database?\nSQLite"),
            item("agent", "assistant_text", "ok"),
            item("system", "assistant_text", " OK. "),
            item("user", "assistant_text", "ok"),
        ]});
        let got: Vec<(Who, String)> = lines(&page).into_iter().map(|l| (l.who, l.text)).collect();
        assert_eq!(
            got,
            vec![
                (Who::You, "你好".to_owned()),
                (Who::Captain, "我是 Quoll，负责拆任务。".to_owned()),
                (Who::Captain, "好的，我去看一下 worker 的结果。".to_owned()),
                (Who::You, "回答你的问题：Python".to_owned()),
                (Who::You, "> Which database?\n\nSQLite".to_owned()),
                (Who::Captain, "ok".to_owned()),
            ]
        );
        assert!(lines(&json!({"oops": 1})).is_empty());
    }

    #[test]
    fn esc_in_the_terminal_marks_the_message_it_stopped() {
        let row = |turn: &str, kind: &str, body: &str| json!({"id": format!("{turn}{kind}"), "turnId": turn, "origin": "user", "kind": kind, "body": body});
        let ls = lines(&json!({"items": [
            row("t_1", "user_text", "one"),
            row("t_1", "assistant_text", "half an"),
            row("t_1", "event", "interrupted"),
            row("t_2", "user_text", "two"),
            row("t_2", "event", "error (other): interrupted"),
        ]}));
        let sent: Vec<Sent> = ls.iter().map(|l| l.sent).collect();
        assert_eq!(sent, [Sent::Stopped, Sent::Plain, Sent::Plain]);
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

    #[test]
    fn what_captain_said_in_a_news_turn_shows_once() {
        let item = |turn: &str, origin: &str, body: &str| json!({"turnId": turn, "origin": origin, "kind": "assistant_text", "body": body});
        let page = json!({"items": [
            item("t1", "captain_say", "The review is done."),
            item("t1", "agent", "The review is done, in more words."),
            item("t2", "agent", "Nobody said this one yet."),
            item("t3", "captain_say", "Started it."),
            item("t3", "user", "An answer to the person stays."),
        ]});
        let got: Vec<String> = lines(&page).into_iter().map(|l| l.text).collect();
        assert_eq!(
            got,
            [
                "The review is done.",
                "Nobody said this one yet.",
                "Started it.",
                "An answer to the person stays.",
            ]
        );
    }

    #[test]
    fn only_the_newest_list_of_prs_shows() {
        let row = |id: &str, kind: &str, body: &str| json!({"id": id, "turnId": id, "origin": "captain_say", "kind": kind, "body": body});
        let page = json!({"items": [
            row("m_1", "assistant_text", "1. #7, 2. #8"),
            row("m_2", "event", "pr-list m_1 -"),
            row("m_3", "assistant_text", "The checks of #8 failed."),
            row("m_4", "assistant_text", "1. #8"),
            row("m_5", "event", "pr-list m_4 m_1"),
        ]});
        let got: Vec<String> = lines(&page).into_iter().map(|l| l.text).collect();
        assert_eq!(got, ["The checks of #8 failed.", "1. #8"]);
    }

    #[test]
    fn the_last_step_is_this_turns_newest_tool_call() {
        let page = |rows: &[(&str, &str)]| {
            let items: Vec<Value> = rows
                .iter()
                .map(|(kind, body)| json!({"origin": "user", "kind": kind, "body": body}))
                .collect();
            json!({ "items": items })
        };
        let ask = ("user_text", "disk is full");
        let (a, b) = (("tool_call", "Bash: ls"), ("tool_call", "Read: a.md\nx"));
        let step = |rows: &[(&str, &str)]| last_step(&page(rows));
        assert_eq!(step(&[ask, a, b]), Some("读 a.md".to_owned()));
        assert_eq!(step(&[ask, a, ("event", "x")]), Some("运行 ls".to_owned()));
        assert_eq!(step(&[ask, a, ("assistant_text", "done")]), None);
        assert_eq!(step(&[a, ask]), None);
        assert_eq!(last_step(&json!({"oops": 1})), None);
        let long = ("tool_call", "Read: /Users/a/b/repo/src/main.rs");
        assert_eq!(step(&[ask, long]), Some("读 …/src/main.rs".to_owned()));
        let web = ("tool_call", "Bash: ls https://x.y/a/b/c src/a/b/c");
        assert_eq!(
            step(&[ask, web]),
            Some("运行 ls https://x.y/a/b/c src/a/b/c".to_owned())
        );
        let say = ("tool_call", "Bash: capi captain say 'done'");
        assert_eq!(step(&[ask, say]), None);
        let capi = ("tool_call", "Bash: capi whoami --json");
        assert_eq!(step(&[ask, capi]), Some("查看任务情况".to_owned()));
    }

    #[test]
    fn a_long_turn_says_how_long_and_then_where_to_look() {
        let text = |s| thinking_text(Duration::from_secs(s));
        assert_eq!(text(2), "在想…");
        assert_eq!(text(42), "在想… 42 秒");
        assert_eq!(text(75), "在想… 1 分 15 秒");
        assert_eq!(text(130), "在想… 2 分 10 秒");
        assert_eq!(thinking_hint(Duration::from_secs(119)), None);
        assert!(thinking_hint(Duration::from_secs(130)).is_some());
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
