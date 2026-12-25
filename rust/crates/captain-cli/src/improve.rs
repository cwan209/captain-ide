//! `capi task improve` for a person, and for Quoll, which passes it on in the chat.

use std::fmt::Write as _;

use captain_client::report::figures::{dur, money};
use serde_json::Value;

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn number(v: &Value, key: &str) -> f64 {
    v.get(key).and_then(Value::as_f64).unwrap_or_default()
}

/// What a change could save, the person's attention first.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn saving(p: &Value) -> String {
    let now = p.get("now").unwrap_or(&Value::Null);
    let share = number(p, "share");
    if text(p, "saves") == "attention" {
        let calls = number(now, "calledBack");
        return format!(
            "you were called back {calls:.0} times, about {:.0} would be left",
            calls * (1.0 - share)
        );
    }
    let (ms, usd) = (number(now, "ms") * share, number(now, "usd") * share);
    format!("about {} and {} less", dur(ms as u64), money(usd, false))
}

/// `None` for any other method.
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    if method != "task.improve" {
        return None;
    }
    let got = result.get("improvements").unwrap_or(&Value::Null);
    if got.is_null() {
        return Some("Nothing kept yet. Leave out --saved to have it looked at.".into());
    }
    let tasks = got
        .get("tasks")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let back = got.get("calledBack").unwrap_or(&Value::Null);
    let mut out = format!(
        "{tasks} tasks. After you approved a plan, you were called back {:.0} times, {:.0} of them for something that closed before you did anything.",
        number(back, "times"),
        number(back, "closedByThemselves")
    );
    let points = got.get("points").and_then(Value::as_array);
    let points = points.map_or(&[][..], Vec::as_slice);
    if points.is_empty() {
        out.push_str("\nNothing worth a change.");
    }
    for (i, p) in points.iter().enumerate() {
        let _ = write!(
            out,
            "\n\n{}. {} ({})\n   {}\n   {}",
            i + 1,
            text(p, "title"),
            saving(p),
            text(p, "problem"),
            text(p, "change")
        );
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_short_list_with_what_each_saves() {
        let r = json!({"improvements": {"tasks": [{}, {}], "calledBack": {"times": 12, "closedByThemselves": 3},
        "points": [
            {"saves": "attention", "title": "Fewer cards", "problem": "P.", "change": "C.", "share": 0.75,
             "now": {"calledBack": 8, "ms": 60000, "usd": 0}},
            {"saves": "time", "title": "One script", "problem": "P.", "change": "C.", "share": 0.5,
             "now": {"calledBack": 0, "ms": 240_000, "usd": 3}},
        ]}});
        let got = render("task.improve", &r).unwrap();
        assert!(
            got.starts_with("2 tasks. After you approved a plan, you were called back 12 times, 3")
        );
        assert!(
            got.contains(
                "1. Fewer cards (you were called back 8 times, about 2 would be left)\n   P.\n   C."
            ),
            "{got}"
        );
        assert!(got.contains("2. One script (about 2"), "{got}");
        let none = render("task.improve", &json!({"improvements": null})).unwrap();
        assert!(none.starts_with("Nothing kept yet"));
        assert_eq!(render("task.get", &r), None);
    }
}
