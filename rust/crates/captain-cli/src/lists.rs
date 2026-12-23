//! `capi ask list` and `capi run list` in a terminal. The full form is 16 and 29 lines for each,
//! the closed ones among them, which hid what waits for the person (exploratory I68, 12/23).
//! Agents, scripts and pipes read on: they get the full form.

use std::fmt::Write as _;

use serde_json::Value;

use crate::output::short_id;

/// `None` for any other method, and for an answer that is not a list.
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    let render: fn(&[Value]) -> String = match method {
        "ask.list" => asks,
        "run.list" => runs,
        _ => return None,
    };
    let mut out = render(result.get("items")?.as_array()?);
    if let Some(c) = result.get("nextCursor").and_then(Value::as_str) {
        let _ = write!(out, "\nThere are more: --cursor {c}");
    }
    Some(out)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The open ones in full, as nothing else shows an ask; of the others only how many.
fn asks(items: &[Value]) -> String {
    let (open, closed): (Vec<_>, Vec<_>) = items.iter().partition(|a| text(a, "state") == "open");
    let mut out = String::new();
    for a in &open {
        let _ = write!(
            out,
            "{}  {}",
            short_id(text(a, "id")),
            text(a, "kind").replace('_', " ")
        );
        if !text(a, "taskId").is_empty() {
            let _ = write!(out, "  {}", short_id(text(a, "taskId")));
        }
        if text(a, "routeTo") != "user" {
            let _ = write!(out, "  (for {}, not you)", text(a, "routeTo"));
        }
        out.push('\n');
        for l in text(a, "body").lines() {
            let _ = writeln!(out, "  {l}");
        }
        let options = a.get("options").and_then(Value::as_array);
        let options: Vec<&str> = options
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !options.is_empty() {
            let _ = writeln!(out, "  Answers it offers: {}", options.join(" | "));
        }
        out.push('\n');
    }
    if open.is_empty() {
        out.push_str("Nothing is open.");
    } else {
        out.push_str("Answer: capi ask answer <id> --text \"…\"");
        if open.iter().any(|a| text(a, "kind") == "permission") {
            out.push_str("\nPermission: capi ask decide <id> --decision allow|deny");
        }
    }
    if !closed.is_empty() {
        let _ = write!(
            out,
            "\n{} closed not shown (--json has them).",
            closed.len()
        );
    }
    out
}

fn runs(items: &[Value]) -> String {
    if items.is_empty() {
        return "No runs yet: capi run start <task id>".into();
    }
    let lines = items.iter().map(|r| {
        let task = match text(r, "taskId") {
            "" => "-",
            id => &short_id(id),
        };
        let started = text(r, "createdAt").get(..16).unwrap_or_default();
        format!(
            "{:<10}  {:<18}  {:<8}  {task:<10}  {}Z  {}",
            short_id(text(r, "id")),
            text(r, "state").replace('_', " "),
            text(r, "role"),
            started.replace('T', " "),
            text(r, "model"),
        )
        .trim_end()
        .to_owned()
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_is_open_reads_in_full_and_the_rest_is_counted() {
        let r = json!({"items": [
            {"id": "a_00000000000000000000000000000001", "taskId": "t_00000000000000000000000000000002",
             "kind": "question", "routeTo": "user", "state": "open", "body": "Which?\nBlue or green.",
             "options": ["blue", "green"]},
            {"id": "a_00000000000000000000000000000003", "taskId": null, "kind": "permission",
             "routeTo": "leader", "state": "open", "body": "ls"},
            {"id": "a_00000000000000000000000000000004", "kind": "event", "state": "dismissed",
             "routeTo": "user", "body": "old"},
        ], "nextCursor": "c1"});
        assert_eq!(
            render("ask.list", &r).unwrap(),
            "a_00000001  question  t_00000002\n  Which?\n  Blue or green.\n  Answers it offers: blue | green\n\n\
             a_00000003  permission  (for leader, not you)\n  ls\n\n\
             Answer: capi ask answer <id> --text \"…\"\n\
             Permission: capi ask decide <id> --decision allow|deny\n\
             1 closed not shown (--json has them).\n\
             There are more: --cursor c1"
        );
        let none = json!({"items": [], "nextCursor": null});
        assert_eq!(render("ask.list", &none).unwrap(), "Nothing is open.");
        assert!(render("ask.trees", &r).is_none());
    }

    #[test]
    fn a_line_per_run() {
        let r = json!({"items": [
            {"id": "r_00000000000000000000000000000001", "taskId": "t_00000000000000000000000000000002",
             "role": "worker", "state": "working", "model": "opus", "createdAt": "2026-12-23T13:26:00.728Z"},
            {"id": "r_00000000000000000000000000000003", "taskId": null, "role": "captain",
             "state": "waiting_permission", "model": null, "createdAt": "2026-12-23T13:20:00.000Z"},
        ]});
        assert_eq!(
            render("run.list", &r).unwrap(),
            "r_00000001  working             worker    t_00000002  2026-12-23 13:26Z  opus\n\
             r_00000003  waiting permission  captain   -           2026-12-23 13:20Z"
        );
    }
}
