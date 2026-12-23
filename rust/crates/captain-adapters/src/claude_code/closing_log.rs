//! The words a session's last finished turn ended with, whole: what the agent told whoever reads it
//! when it had done its work (`task.result`). [`super::session_log`] keeps only a line of each reply.

use serde_json::Value;

use super::recall::human_prompt;
use crate::types::ClosingReply;

/// Reads replies in order. Claude writes one reply as several lines, one per part, all with the
/// message's id: the text parts of one reply belong together.
#[derive(Default)]
struct Reader {
    id: String,
    parts: Vec<String>,
    last: Option<ClosingReply>,
    /// Between two turns.
    idle: bool,
    /// The person began this turn after the agent had said its result: a "thanks" and its "you are
    /// welcome" are no new result (Mac mini 12/23), unless the work is handed over again in it.
    talk: bool,
}

/// All notes Captain types into a session it resumed hold this: they are not the person's.
const RESUMED: &str = "Captain restarted";

/// Begins what the daemon says to a leader whose turn ended on a question nobody will read. The
/// reply to it ("settled", or that a card is made) is not the result: the words before it are.
pub const QUESTIONS_NOT_ASKED: &str = "[questions not asked]";

impl Reader {
    fn line(&mut self, rec: &Value) {
        let is = |key: &str| rec.get(key).and_then(Value::as_bool) == Some(true);
        if is("isSidechain") || is("isApiErrorMessage") {
            return;
        }
        if str_at(rec, "type") != Some("assistant") {
            self.prompt(rec, is("isMeta"));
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
            if hands_over(item) {
                self.talk = false;
            }
            if str_at(item, "type") == Some("text")
                && let Some(text) = str_at(item, "text").map(str::trim)
                && !text.is_empty()
            {
                self.parts.push(text.to_owned());
            }
        }
        // Words before a tool call are a step on the way, not the end of the turn.
        let ended = str_at(message, "stop_reason").is_some_and(|s| s != "tool_use");
        self.idle = ended;
        if ended
            && !self.talk
            && !self.parts.is_empty()
            && let Some(at) = str_at(rec, "timestamp")
        {
            self.last = Some(ClosingReply {
                text: self.parts.join("\n\n"),
                at: at.to_owned(),
            });
        }
    }

    /// A line that is no reply: it may begin a turn, or bring news into one.
    fn prompt(&mut self, rec: &Value, meta: bool) {
        let kind = |at: &str| rec.pointer(at).and_then(Value::as_str);
        let from = kind("/origin/kind").or_else(|| kind("/attachment/origin/kind"));
        if from.is_some_and(|k| k != "human") {
            // Captain's news, such as "every subtask is done": what follows is about the work.
            self.talk = self.idle && self.last.is_some() && says(rec, QUESTIONS_NOT_ASKED);
        } else if self.idle
            && !meta
            && let Some(p) = human_prompt(rec).filter(|p| !p.trim().is_empty())
        {
            self.talk = self.last.is_some() && !p.contains(RESUMED);
        }
    }
}

/// `capi task set <id> --intent verify`.
fn hands_over(item: &Value) -> bool {
    let command = item.pointer("/input/command").and_then(Value::as_str);
    command.is_some_and(|c| c.contains("--intent verify") || c.contains("--intent=verify"))
}

/// The text of a message to the agent, in any of the shapes the transcript has for it.
fn says(v: &Value, words: &str) -> bool {
    match v {
        Value::String(s) => s.contains(words),
        Value::Array(a) => a.iter().any(|v| says(v, words)),
        Value::Object(o) => o.values().any(|v| says(v, words)),
        _ => false,
    }
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// The closing words of one transcript, not what was said to the person about them later; `None`
/// when no turn ended with any.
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

    fn prompt(kind: &str, text: &str) -> Value {
        json!({"type": "user", "origin": {"kind": kind}, "message": {"content": text}})
    }

    #[test]
    fn talk_after_the_result_does_not_replace_it() {
        let said = |id: &str, t: &str| reply(id, "T", Some("end_turn"), &text(t));
        let mut lines = vec![
            prompt("human", "the brief"),
            said("m1", "Use SQLite."),
            prompt("human", "谢谢，收到了。"),
            said("m2", "You are welcome."),
        ];
        assert_eq!(read(&lines).unwrap().text, "Use SQLite.");
        // Looking something up for an answer is still talk.
        lines.push(prompt("human", "why?"));
        let look = json!([{"type": "tool_use", "name": "Bash", "input": {"command": "ls"}}]);
        lines.push(reply("m3", "T", Some("tool_use"), &look));
        lines.push(json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}}));
        lines.push(said("m4", "It is one file."));
        assert_eq!(read(&lines).unwrap().text, "Use SQLite.");

        let mut again = lines.clone();
        again.push(prompt("human", "add a table"));
        let over = json!([{"type": "tool_use", "name": "Bash",
            "input": {"command": "capi task set t_1 --intent verify --expect-version 7"}}]);
        again.push(reply("m5", "T", Some("tool_use"), &over));
        again.push(said("m6", "Use SQLite, see the table."));
        assert_eq!(read(&again).unwrap().text, "Use SQLite, see the table.");

        let mut news = prompt("peer", "Every subtask is done.");
        news["isMeta"] = json!(true);
        for next in [
            news,
            prompt("human", "Captain restarted and your session was resumed."),
        ] {
            let mut more = lines.clone();
            more.extend([next, said("m7", "All of it works.")]);
            assert_eq!(read(&more).unwrap().text, "All of it works.");
        }
    }

    /// "settled" stood in the result page in place of the leader's report (real Claude, 12/23).
    #[test]
    fn the_answer_about_unasked_questions_is_not_the_result() {
        let said = |id: &str, t: &str| reply(id, "T", Some("end_turn"), &text(t));
        let mut told = prompt("peer", &format!("{QUESTIONS_NOT_ASKED} Your turn ended on"));
        told["isMeta"] = json!(true);
        let mut lines = vec![
            prompt("human", "the brief"),
            said("m1", "Both parts are in. Please check the hours."),
            told,
            said("m2", "settled"),
        ];
        let report = "Both parts are in. Please check the hours.";
        assert_eq!(read(&lines).unwrap().text, report);
        lines.push(prompt("peer", "The person answered: 8:00."));
        lines.push(said("m3", "The hours are 8:00 now."));
        assert_eq!(read(&lines).unwrap().text, "The hours are 8:00 now.");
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
