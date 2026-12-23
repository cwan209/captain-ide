//! `capi task result` for a person: the words themselves, then a line per subtask.

use std::fmt::Write as _;

use serde_json::Value;

/// `None` for any other method.
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    if method != "task.result" {
        return None;
    }
    let text = |v: &Value| v.get("text").and_then(Value::as_str).map(str::to_owned);
    let mut out = result.get("reply").and_then(text).unwrap_or_default();
    let subtasks = result.get("subtasks").and_then(Value::as_array);
    for s in subtasks.into_iter().flatten() {
        let id = s.get("taskId").and_then(Value::as_str).unwrap_or_default();
        let said = text(s).unwrap_or_default();
        let first = said.lines().next().unwrap_or_default();
        if !out.is_empty() {
            out.push('\n');
        }
        let _ = write!(out, "{id}  {first}");
    }
    if out.is_empty() {
        "No closing words yet: its agent has not finished a turn, or its session log is gone."
            .clone_into(&mut out);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_words_come_first_then_a_line_per_subtask() {
        let r = json!({"reply": {"text": "Done.\nAll of it."},
            "subtasks": [{"taskId": "t_1", "text": "Built it.\nMore."}]});
        let got = render("task.result", &r);
        assert_eq!(got.as_deref(), Some("Done.\nAll of it.\nt_1  Built it."));
        let none = render("task.result", &json!({"reply": null, "subtasks": []}));
        assert!(none.is_some_and(|t| t.starts_with("No closing words yet")));
        assert_eq!(render("task.get", &r), None);
    }
}
