//! What an agent said and ran as `run.steps` tells it, for a log that is not one JSON object a
//! line: Codex works in a terminal, whose output is only a picture.

use serde_json::Value;

use super::{Item, Step, text, unix_seconds};

/// The items of a `run.steps` answer. A step of a kind not known here is skipped.
#[must_use]
pub fn items(answer: &Value) -> Vec<Item> {
    let steps = answer.get("steps").and_then(Value::as_array);
    steps.into_iter().flatten().filter_map(item).collect()
}

fn item(v: &Value) -> Option<Item> {
    let own = |key| text(v, key).unwrap_or_default().to_owned();
    match text(v, "kind")? {
        "said" => Some(Item::Note(own("text"))),
        "failed" => Some(Item::Failed(own("text"))),
        "ran" => Some(Item::Step(Step {
            id: String::new(),
            tool: own("tool"),
            what: own("what"),
            why: text(v, "why").map(str::to_owned),
            out: own("out"),
            cut: v.get("outCut").and_then(Value::as_bool) == Some(true),
            ok: v.get("ok").and_then(Value::as_bool),
            code: v
                .get("exitCode")
                .and_then(Value::as_i64)
                .and_then(|c| i32::try_from(c).ok()),
            start: text(v, "startedAt").and_then(unix_seconds),
            end: text(v, "endedAt").and_then(unix_seconds),
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn steps_come_back_as_they_were_told() {
        let all = items(&json!({"earlier": 0, "steps": [
            {"kind": "said", "text": "I run the tests."},
            {"kind": "ran", "tool": "Bash", "what": "make test", "ok": false, "exitCode": 2,
             "startedAt": "1970-01-01T00:01:00Z", "out": "FAILED", "outCut": true},
            {"kind": "dreamt"},
            {"kind": "failed", "text": "no network"}]}));
        assert_eq!(all.len(), 3);
        assert_eq!(all[0], Item::Note("I run the tests.".into()));
        assert_eq!(all[2], Item::Failed("no network".into()));
        let Item::Step(s) = &all[1] else {
            panic!("a step");
        };
        assert_eq!((s.code(), s.ok, s.cut), (Some(2), Some(false), true));
        assert_eq!((s.start, s.end, s.out.as_str()), (Some(60), None, "FAILED"));
    }
}
