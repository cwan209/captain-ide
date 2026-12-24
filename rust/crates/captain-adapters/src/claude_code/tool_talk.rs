//! Tool calls in the stream of a headless Claude. Its hooks do not say when a call starts, and only
//! here is what every call gave back in one place.

use serde_json::Value;

use super::tool_summary::summarize_tool;
use crate::types::{RawSignal, ToolTalk};

#[must_use]
pub fn tool_talk(raw: &RawSignal) -> Vec<ToolTalk> {
    let RawSignal::Stream { data } = raw else {
        return Vec::new();
    };
    let content = data
        .pointer("/message/content")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let text = |b: &Value, key: &str| b.get(key).and_then(Value::as_str).map(str::to_owned);
    content
        .iter()
        .filter_map(|b| match b.get("type").and_then(Value::as_str)? {
            "tool_use" => Some(ToolTalk::Starts {
                id: text(b, "id")?,
                what: summarize_tool(&text(b, "name")?, b.get("input"), None).summary,
            }),
            "tool_result" => Some(ToolTalk::Ends {
                id: text(b, "tool_use_id")?,
                result: b.get("content").map(Value::to_string).unwrap_or_default(),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn talk(kind: &str, block: &Value) -> Vec<ToolTalk> {
        tool_talk(&RawSignal::Stream {
            data: json!({ "type": kind, "message": { "content": [{ "type": "text", "text": "x" }, block] } }),
        })
    }

    #[test]
    fn a_call_starts_and_ends_with_what_it_gave_back() {
        let call = json!({ "type": "tool_use", "id": "u1", "name": "Bash", "input": { "command": "make test" } });
        let started = ToolTalk::Starts {
            id: "u1".into(),
            what: "Bash: make test".into(),
        };
        assert_eq!(talk("assistant", &call), [started]);
        let back = json!({ "type": "tool_result", "tool_use_id": "u1", "content": "ok" });
        let ended = ToolTalk::Ends {
            id: "u1".into(),
            result: "\"ok\"".into(),
        };
        assert_eq!(talk("user", &back), [ended]);
    }

    #[test]
    fn other_lines_say_nothing() {
        let result = json!({ "type": "result", "result": "done" });
        assert_eq!(tool_talk(&RawSignal::Stream { data: result }), []);
    }
}
