//! What a line of an agy session (Antigravity CLI 1.6.4, which runs Gemini) says. Its calls carry
//! no id: their results follow in the order the model made them.

use serde_json::{Value, json};

use super::{Item, Log, step, tail, text, unix_seconds};
use crate::gemini_call;

/// One of the two lines with times above every result.
fn time(content: &str, name: &str) -> Option<i64> {
    let mut head = content.lines().take(2);
    let at = head.find_map(|l| l.strip_prefix(name)?.strip_prefix(" At: "))?;
    unix_seconds(at)
}

/// What a tool printed, without what agy writes above it for the model.
fn printed(content: &str) -> &str {
    if let Some((_, out)) = content.split_once("\nCommand output:\n") {
        return out;
    }
    let mut rest = content;
    while rest.starts_with("Created At: ") || rest.starts_with("Completed At: ") {
        rest = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    rest
}

impl Log {
    /// One line, written at `at`. Whether it said anything new.
    pub(super) fn gemini_line(&mut self, v: &Value, at: Option<i64>) -> bool {
        let before = self.items.len();
        match (text(v, "source"), text(v, "type")) {
            (_, Some("PLANNER_RESPONSE")) => {
                self.note(text(v, "content").unwrap_or_default());
                let calls = v.get("tool_calls").and_then(Value::as_array);
                for call in calls.into_iter().flatten().filter_map(gemini_call::call) {
                    // The answer it belongs to: a later one doesn't take its result.
                    let id = v["step_index"].to_string();
                    let known = json!({ "id": id, "name": call.name, "input": call.input });
                    let mut s = step(&known, at);
                    if s.what.is_empty() {
                        let args = call.input.as_object();
                        let first = args.and_then(|a| a.values().find_map(Value::as_str));
                        call.subject()
                            .or(first)
                            .unwrap_or_default()
                            .clone_into(&mut s.what);
                    }
                    self.items.push(Item::Step(s));
                }
                self.items.len() > before
            }
            (_, Some("ERROR_MESSAGE")) => {
                let Some(why) = text(v, "error") else {
                    return false;
                };
                // Each further try writes its own.
                self.items.pop_if(|i| matches!(i, Item::Failed(_)));
                self.items.push(Item::Failed(why.trim().to_owned()));
                true
            }
            (Some("MODEL"), Some(_)) => self.gemini_result(v, at),
            _ => false,
        }
    }

    fn gemini_result(&mut self, v: &Value, at: Option<i64>) -> bool {
        let last = self.items.iter().rev().find_map(|i| match i {
            Item::Step(s) => Some(s.id.clone()),
            _ => None,
        });
        let open = self.items.iter_mut().find_map(|i| match i {
            Item::Step(s) if Some(&s.id) == last.as_ref() && s.ok.is_none() => Some(s),
            _ => None,
        });
        let Some(step) = open else {
            return false;
        };
        let content = text(v, "content").unwrap_or_default();
        let code = v.get("exit_code").and_then(Value::as_i64);
        step.code = code.and_then(|c| i32::try_from(c).ok()).filter(|c| *c != 0);
        let stopped = matches!(text(v, "status"), Some("ERROR" | "INVALID" | "CANCELED"));
        step.ok = Some(!stopped && step.code.is_none());
        step.start = time(content, "Created").or(step.start);
        step.end = time(content, "Completed").or(at);
        (step.out, step.cut) = tail(printed(content).trim_end());
        true
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::{Item, Log, unix_seconds};

    fn read(lines: &[Value]) -> Vec<Item> {
        let mut log = Log::default();
        for l in lines {
            log.push(format!("{l}\n").as_bytes());
        }
        log.items
    }

    #[test]
    fn a_gemini_session_reads_like_one_of_claude() {
        let at = "2026-12-25T18:41:06Z";
        let times = "Created At: 2026-12-25T18:41:06Z\nCompleted At: 2026-12-25T18:41:09Z\n";
        let items = read(&[
            json!({ "step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "created_at": at, "content": "do it" }),
            json!({ "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "created_at": at,
                "content": "I test it.", "tool_calls": [
                    { "name": "run_command", "args": { "CommandLine": "npm test", "toolSummary": "[1] test" } },
                    { "name": "read_file", "args": { "Path": "/w/a" } }] }),
            json!({ "step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "DONE", "exit_code": 1, "created_at": at,
                "content": format!("{times}Command exited with code 1.\n\nHint.\n\nCommand output:\n1 failed\r\n") }),
            json!({ "step_index": 3, "source": "MODEL", "type": "GENERIC", "status": "DONE", "created_at": at,
                "content": format!("{times}hello") }),
            json!({ "step_index": 4, "source": "SYSTEM", "type": "ERROR_MESSAGE", "error": "429 (attempt 1)", "created_at": at }),
            json!({ "step_index": 5, "source": "SYSTEM", "type": "ERROR_MESSAGE", "error": "429 (attempt 2)", "created_at": at }),
        ]);
        let [
            Item::Note(said),
            Item::Step(test),
            Item::Step(file),
            Item::Failed(why),
        ] = &items[..]
        else {
            panic!("{items:?}");
        };
        assert_eq!(said, "I test it.");
        assert_eq!(
            (test.tool.as_str(), test.what.as_str()),
            ("Bash", "npm test")
        );
        assert_eq!((test.code(), test.ok), (Some(1), Some(false)));
        assert_eq!((test.out.as_str(), test.criteria()), ("1 failed", vec![1]));
        assert_eq!(test.end.unwrap() - test.start.unwrap(), 3);
        assert_eq!((file.what.as_str(), file.out.as_str()), ("/w/a", "hello"));
        assert_eq!((file.ok, why.as_str()), (Some(true), "429 (attempt 2)"));
    }

    /// agy writes a result's times in the computer's time zone (a Mac in Melbourne).
    #[test]
    fn a_results_times_are_in_the_persons_time_zone() {
        let items = read(&[
            json!({ "step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "created_at": "2026-12-25T20:47:59Z",
                "tool_calls": [{ "name": "run_command", "args": { "CommandLine": "ls" } }] }),
            json!({ "step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "DONE", "exit_code": 0, "created_at": "2026-12-25T20:48:01Z",
                "content": "Created At: 2026-12-26T07:48:01+11:00\nCompleted At: 2026-12-26T07:48:03+11:00\nx" }),
        ]);
        let Item::Step(s) = &items[0] else {
            panic!("{items:?}");
        };
        let from = unix_seconds("2026-12-25T20:48:01Z");
        assert_eq!((s.start, s.end), (from, from.map(|t| t + 2)));
    }

    #[test]
    fn a_result_goes_to_a_call_of_the_last_answer() {
        let call = |n: i64, what: &str| {
            json!({ "step_index": n, "source": "MODEL", "type": "PLANNER_RESPONSE",
                "tool_calls": [{ "name": "run_command", "args": { "CommandLine": what } }] })
        };
        let items = read(&[
            call(1, "lost"),
            call(2, "seen"),
            json!({ "step_index": 3, "source": "MODEL", "type": "GENERIC", "status": "CANCELED", "content": "Step was canceled" }),
        ]);
        let ok: Vec<_> = items
            .iter()
            .map(|i| match i {
                Item::Step(s) => (s.what.as_str(), s.ok),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(ok, [("lost", None), ("seen", Some(false))]);
    }
}
