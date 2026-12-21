//! The conversation with Captain, as the person reads it (#601): what they wrote and what Captain
//! answered, from `captain.history`. Captain's terminal also shows its skill text, the English
//! frames around worker messages and every tool call; those stay in the terminal view.

use crate::store::model::Data;
use crate::{t, tf};
use serde::Deserialize;
use serde_json::Value;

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
    /// When it was written, seconds since 1970; none while the person's own message is on its
    /// way to the history.
    pub at: Option<i64>,
}

impl Line {
    /// The same words from the same side, whatever their time: the person's message shown on
    /// Enter is the one the history brings back.
    #[must_use]
    pub fn same_words(&self, other: &Self) -> bool {
        self.who == other.who && self.text == other.text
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

#[derive(Deserialize)]
struct Page {
    items: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    origin: String,
    kind: String,
    body: String,
    #[serde(rename = "createdAt", default)]
    created_at: String,
}

/// The conversation in `captain.history`'s answer, oldest first, as the daemon sends a page
/// (#633: reversing it put the newest at the top).
/// Something that does not parse reads as no conversation: the terminal view still has it all.
#[must_use]
pub fn lines(history: &Value) -> Vec<Line> {
    let Ok(page) = Page::deserialize(history) else {
        return Vec::new();
    };
    page.items
        .into_iter()
        .filter_map(|i| {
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
            let at = crate::store::model::unix_seconds(&i.created_at);
            (!text.is_empty()).then_some(Line { who, text, at })
        })
        .collect()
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
