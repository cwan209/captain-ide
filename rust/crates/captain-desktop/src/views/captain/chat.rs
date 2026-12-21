//! The conversation with Captain, as the person reads it (#601): what they wrote and what Captain
//! answered, from `captain.history`. Captain's terminal also shows its skill text, the English
//! frames around worker messages and every tool call; those stay in the terminal view.

use crate::t;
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
                // Captain's answers, also to a worker's news: that is what it tells the person.
                (_, "assistant_text") => Who::Captain,
                _ => return None,
            };
            let text = i.body.trim().to_owned();
            (!text.is_empty()).then_some(Line { who, text })
        })
        .collect()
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
        ]});
        let got: Vec<(Who, String)> = lines(&page).into_iter().map(|l| (l.who, l.text)).collect();
        assert_eq!(
            got,
            vec![
                (Who::You, "你好".to_owned()),
                (Who::Captain, "我是 Captain，负责拆任务。".to_owned()),
                (Who::Captain, "好的，我去看一下 worker 的结果。".to_owned()),
            ]
        );
        assert!(lines(&json!({"oops": 1})).is_empty());
    }
}
