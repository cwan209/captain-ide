//! `capi task tree` in a terminal: a line per task. The full form is 37 lines for each, which hid
//! the list it is for. Agents, scripts and pipes read on: they get the full form.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde_json::Value;

use crate::output::short_id;

/// `None` for any other method, and for an answer that is not a list of tasks.
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    if method != "task.tree" {
        return None;
    }
    let nodes = result.get("nodes")?.as_array()?;
    if nodes.is_empty() {
        return Some("No tasks yet: capi task new \"<title>\" --repo <repository>".into());
    }
    let ids: BTreeSet<&str> = nodes.iter().map(|n| text(n, "id")).collect();
    let mut out = String::new();
    // A subtree's root has a parent too, one that is not listed.
    for n in nodes.iter().filter(|n| !ids.contains(text(n, "parentId"))) {
        line(nodes, n, 0, &mut out);
    }
    out.truncate(out.trim_end().len());
    Some(out)
}

fn text<'a>(n: &'a Value, key: &str) -> &'a str {
    n.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn line(nodes: &[Value], n: &Value, depth: usize, out: &mut String) {
    let id = text(n, "id");
    let title = text(n, "title").replace('\n', " ");
    let state = text(n, "displayState").replace('_', " ");
    let _ = write!(
        out,
        "{:<10}  {state:<11}  {:indent$}{title}",
        short_id(id),
        "",
        indent = depth * 2
    );
    let badge = |key: &str| {
        let count = n.get("badges").and_then(|b| b.get(key));
        count.and_then(Value::as_u64).unwrap_or_default()
    };
    let mut more = Vec::new();
    if badge("total") > 0 {
        more.push(format!("{} of {} done", badge("done"), badge("total")));
    }
    if badge("asksForUser") > 0 {
        more.push(format!("{} waiting for you", badge("asksForUser")));
    }
    if !more.is_empty() {
        let _ = write!(out, "  ({})", more.join(", "));
    }
    out.push('\n');
    // Not itself: a task that names itself as parent would never end.
    let children = nodes
        .iter()
        .filter(|c| text(c, "parentId") == id && text(c, "id") != id);
    for c in children {
        line(nodes, c, depth + 1, out);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_line_per_task_under_its_parent() {
        let r = json!({"nodes": [
            {"id": "t_00000000000000000000000000000001", "parentId": "t_far", "title": "Dark mode",
             "displayState": "running", "badges": {"total": 2, "done": 1, "asksForUser": 1}},
            {"id": "t_00000000000000000000000000000003", "parentId": null, "title": "登录页",
             "displayState": "ready", "badges": {"total": 0, "done": 0, "asksForUser": 0}},
            {"id": "t_00000000000000000000000000000002", "displayState": "needs_you",
             "parentId": "t_00000000000000000000000000000001", "title": "Colour\ntokens"},
        ], "deps": []});
        assert_eq!(
            render("task.tree", &r).unwrap(),
            "t_00000001  running      Dark mode  (1 of 2 done, 1 waiting for you)\n\
             t_00000002  needs you      Colour tokens\n\
             t_00000003  ready        登录页"
        );
        assert!(render("task.get", &r).is_none());
        let none = render("task.tree", &json!({"nodes": [], "deps": []})).unwrap();
        assert!(none.contains("capi task new"), "{none}");
    }
}
