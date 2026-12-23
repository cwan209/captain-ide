//! The words a session's last finished turn ended with, whole: what the agent told whoever reads it
//! when it had done its work (`task.result`). [`super::session_log`] keeps only a line of each reply.

use serde_json::Value;

use crate::types::ClosingReply;

/// Reads replies in order. Claude writes one reply as several lines, one per part, all with the
/// message's id: the text parts of one reply belong together.
#[derive(Default)]
struct Reader {
    id: String,
    parts: Vec<String>,
    last: Option<ClosingReply>,
}

impl Reader {
    fn line(&mut self, rec: &Value) {
        let is = |key: &str| rec.get(key).and_then(Value::as_bool) == Some(true);
        if is("isSidechain") || is("isApiErrorMessage") || str_at(rec, "type") != Some("assistant")
        {
            return;
        }
        let Some(message) = rec.get("message") else {
            return;
        };
        if str_at(message, "model") == Some("<synthetic>") {
            return;
        }
        let id = str_at(message, "id").unwrap_or_default();
        if id != self.id {
            id.clone_into(&mut self.id);
            self.parts.clear();
        }
        let content = message.get("content").and_then(Value::as_array);
        for item in content.into_iter().flatten() {
            if str_at(item, "type") == Some("text")
                && let Some(text) = str_at(item, "text").map(str::trim)
                && !text.is_empty()
            {
                self.parts.push(text.to_owned());
            }
        }
        // Words before a tool call are a step on the way, not the end of the turn.
        let ended = str_at(message, "stop_reason").is_some_and(|s| s != "tool_use");
        if ended
            && !self.parts.is_empty()
            && let Some(at) = str_at(rec, "timestamp")
        {
            self.last = Some(ClosingReply {
                text: self.parts.join("\n\n"),
                at: at.to_owned(),
            });
        }
    }
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The closing words of one transcript; `None` when no turn ended with any.
#[must_use]
pub fn closing(log: &str) -> Option<ClosingReply> {
    let mut r = Reader::default();
    for line in log.lines() {
        if let Ok(rec) = serde_json::from_str::<Value>(line) {
            r.line(&rec);
        }
    }
    r.last
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn reply(id: &str, at: &str, stop: Option<&str>, content: &Value) -> Value {
        json!({"type": "assistant", "timestamp": at,
            "message": {"id": id, "model": "claude-opus", "stop_reason": stop, "content": content}})
    }

    fn text(t: &str) -> Value {
        json!([{"type": "text", "text": t}])
    }

    fn read(lines: &[Value]) -> Option<ClosingReply> {
        let log: Vec<String> = lines.iter().map(Value::to_string).collect();
        closing(&format!("{}\nnot json", log.join("\n")))
    }

    #[test]
    fn the_last_finished_turn_is_kept_whole() {
        let got = read(&[
            reply("m1", "T1", Some("end_turn"), &text("First answer.")),
            reply("m2", "T2", Some("tool_use"), &text("Let me check.")),
            reply(
                "m3",
                "T3",
                None,
                &json!([{"type": "thinking", "thinking": "hm"}]),
            ),
            reply(
                "m3",
                "T4",
                Some("end_turn"),
                &text("# Done\n\n- one\n- two\n"),
            ),
        ]);
        let got = got.unwrap();
        assert_eq!(got.text, "# Done\n\n- one\n- two");
        assert_eq!(got.at, "T4");
    }

    #[test]
    fn steps_errors_and_sub_agents_are_not_the_answer() {
        let mut error = reply("m2", "T2", Some("stop_sequence"), &text("API Error: 529"));
        error["isApiErrorMessage"] = json!(true);
        let mut side = reply("m3", "T3", Some("end_turn"), &text("a helper's words"));
        side["isSidechain"] = json!(true);
        let lines = [
            reply("m1", "T1", Some("end_turn"), &text("The answer.")),
            error,
            side,
            reply("m4", "T4", Some("tool_use"), &text("One more look.")),
        ];
        assert_eq!(read(&lines).unwrap().text, "The answer.");
        assert_eq!(read(&lines[1..]), None);
    }
}
