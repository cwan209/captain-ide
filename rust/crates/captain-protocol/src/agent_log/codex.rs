//! What a line of a Codex session file says (codex-cli 0.180.0). Codex writes a command once, when
//! it has ended, with its output and its exit code.

use serde_json::Value;

use super::{Item, Step, tail, text};

/// The words of a message, which come in parts.
fn said(item: &Value) -> Option<String> {
    let parts = item.get("content")?.as_array()?;
    let texts: Vec<&str> = parts.iter().filter_map(|p| text(p, "text")).collect();
    let all = texts.join("\n").trim().to_owned();
    (!all.is_empty()).then_some(all)
}

/// The files a change touched: a table by path, or a list of entries with one.
fn files(item: &Value) -> String {
    let changes = item.get("changes");
    let paths: Vec<&str> = match changes {
        Some(Value::Object(by_path)) => by_path.keys().map(String::as_str).collect(),
        Some(Value::Array(all)) => all.iter().filter_map(|c| text(c, "path")).collect(),
        _ => Vec::new(),
    };
    paths.join(", ")
}

/// `payload` of one line, written at `at`.
pub(super) fn item(payload: &Value, at: Option<i64>) -> Option<Item> {
    match text(payload, "type")? {
        "error" => Some(Item::Failed(text(payload, "message")?.trim().to_owned())),
        "item_completed" => {
            let item = payload.get("item")?;
            let kind = text(item, "type")?;
            let seconds = |key: &str| Some(payload.get(key)?.as_i64()?.div_euclid(1000));
            let end = seconds("completed_at_ms").or(at);
            let mut step = Step {
                start: seconds("started_at_ms").or(at),
                end,
                ok: Some(text(item, "status") != Some("failed")),
                ..Step::default()
            };
            match kind {
                "UserMessage" | "Reasoning" | "Plan" => return None,
                "AgentMessage" => return said(item).map(Item::Note),
                "CommandExecution" => {
                    "Bash".clone_into(&mut step.tool);
                    let command = item.get("command")?.as_array()?;
                    command.last()?.as_str()?.trim().clone_into(&mut step.what);
                    let code = item.get("exit_code").and_then(Value::as_i64);
                    step.code = code.and_then(|c| i32::try_from(c).ok()).filter(|c| *c != 0);
                    step.ok = Some(code == Some(0));
                    let out = text(item, "aggregated_output").unwrap_or_default();
                    (step.out, step.cut) = tail(out.trim_end());
                    // Its start is the moment it was logged; how long it ran is told apart.
                    let ran = item.pointer("/duration/secs").and_then(Value::as_i64);
                    if let (Some(end), Some(ran)) = (end, ran) {
                        step.start = step.start.map(|s| s.min(end - ran));
                    }
                }
                "FileChange" => {
                    "Edit".clone_into(&mut step.tool);
                    step.what = files(item);
                }
                other => {
                    text(item, "tool")
                        .unwrap_or(other)
                        .clone_into(&mut step.tool);
                }
            }
            Some(Item::Step(step))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{Item, Log};

    fn line(payload: &serde_json::Value) -> String {
        json!({ "timestamp": "2026-12-25T08:37:51.851Z", "type": "event_msg", "payload": payload })
            .to_string()
            + "\n"
    }

    fn done(item: &serde_json::Value) -> String {
        line(&json!({ "type": "item_completed", "item": item,
            "started_at_ms": 1_798_187_871_851_i64, "completed_at_ms": 1_798_187_871_851_i64 }))
    }

    #[test]
    fn a_codex_session_reads_like_one_of_claude() {
        let mut log = Log::default();
        for l in [
            done(
                &json!({ "type": "UserMessage", "content": [{ "type": "text", "text": "do it" }] }),
            ),
            done(
                &json!({ "type": "CommandExecution", "command": ["/bin/zsh", "-c", "npm test"],
                "aggregated_output": "1 failed\n", "exit_code": 1, "duration": { "secs": 3, "nanos": 0 } }),
            ),
            done(
                &json!({ "type": "FileChange", "changes": { "src/a.js": {} }, "status": "completed" }),
            ),
            done(
                &json!({ "type": "AgentMessage", "content": [{ "type": "Text", "text": "All done." }] }),
            ),
            line(&json!({ "type": "error", "message": "high demand" })),
        ] {
            log.push(l.as_bytes());
        }
        let [
            Item::Step(test),
            Item::Step(edit),
            Item::Note(said),
            Item::Failed(why),
        ] = &log.items[..]
        else {
            panic!("{:?}", log.items);
        };
        assert_eq!(
            (test.tool.as_str(), test.what.as_str()),
            ("Bash", "npm test")
        );
        assert_eq!((test.code(), test.ok), (Some(1), Some(false)));
        assert_eq!(test.out, "1 failed");
        assert_eq!(test.end.unwrap() - test.start.unwrap(), 3);
        assert_eq!((edit.what.as_str(), edit.ok), ("src/a.js", Some(true)));
        assert_eq!((said.as_str(), why.as_str()), ("All done.", "high demand"));
    }
}
