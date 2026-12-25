//! The accessibility tree (CDP `Accessibility.getFullAXTree`) as indented text, one line per
//! meaningful node, with a ref (`e12`) on every element an agent can act on (§20.3). Text is cheap
//! for a model to read and a ref clicks exactly the node it names.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::BuildHasher;

use serde_json::Value;

/// Roles an agent clicks or types into.
const ACTIONABLE: [&str; 19] = [
    "button",
    "link",
    "textbox",
    "searchbox",
    "checkbox",
    "radio",
    "combobox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "tab",
    "switch",
    "slider",
    "option",
    "listbox",
    "spinbutton",
    "treeitem",
    "gridcell",
    // A `<summary>`.
    "DisclosureTriangle",
];

/// Wrappers that add a line but no meaning; their children are kept.
const SKIP: [&str; 8] = [
    "generic",
    "none",
    "presentation",
    "InlineTextBox",
    "LineBreak",
    "ignored",
    "LayoutTableCell",
    "paragraph",
];

/// The snapshot text and what each ref points at (a `backendDOMNodeId`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    pub refs: HashMap<u32, i64>,
    /// The elements that have a ref, in the order of the page.
    pub named: Vec<Named>,
}

/// An element as a person would call it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    pub n: u32,
    pub role: String,
    /// Its name, or the words in it when it has none.
    pub name: String,
}

const MAX_LINES: usize = 3000;
const MAX_TEXT: usize = 200;

fn value_str<'a>(node: &'a Value, key: &str) -> &'a str {
    node.get(key)
        .and_then(|v| v.get("value"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn clip(s: &str) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() > MAX_TEXT {
        let cut: String = one_line.chars().take(MAX_TEXT).collect();
        format!("{cut}…")
    } else {
        one_line
    }
}

fn props(node: &Value) -> Vec<String> {
    let mut out = Vec::new();
    // The page itself has the focus when nothing on it does.
    let page = node.pointer("/role/value").and_then(Value::as_str) == Some("RootWebArea");
    for p in node
        .get("properties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = p.get("name").and_then(Value::as_str).unwrap_or("");
        let v = p.get("value").and_then(|v| v.get("value"));
        match (name, v) {
            ("checked" | "pressed" | "selected" | "expanded", Some(Value::String(s)))
                if s != "false" =>
            {
                out.push(format!("{name}={s}"));
            }
            (
                "checked" | "pressed" | "selected" | "expanded" | "disabled" | "required"
                | "focused",
                Some(Value::Bool(true)),
            ) => {
                if !(page && name == "focused") {
                    out.push(name.to_owned());
                }
            }
            ("level", Some(Value::Number(n))) => out.push(format!("level={n}")),
            _ => {}
        }
    }
    out
}

fn is_editable(node: &Value) -> bool {
    let of = node.get("properties").and_then(Value::as_array);
    of.is_some_and(|all| {
        all.iter()
            .any(|p| p.get("name").and_then(Value::as_str) == Some("editable"))
    })
}

fn no_children(ids: &Value) -> bool {
    ids.as_array().is_none_or(Vec::is_empty)
}

/// Put a frame's own tree under the `<iframe>` that shows it. Ids count per frame, so the frame's
/// get a prefix.
pub fn graft(nodes: &mut Vec<Value>, owner: i64, frame: &str, mut inner: Vec<Value>) {
    let tag = |v: &Value| Value::from(format!("{frame}:{}", v.as_str().unwrap_or("")));
    let Some(root) = inner.first().and_then(|n| n.get("nodeId")).map(tag) else {
        return;
    };
    let of = |n: &&mut Value| n.get("backendDOMNodeId").and_then(Value::as_i64) == Some(owner);
    let Some(host) = nodes.iter_mut().find(of) else {
        return;
    };
    host["childIds"] = Value::from(vec![root]);
    for n in &mut inner {
        if let Some(id) = n.get("nodeId").map(tag) {
            n["nodeId"] = id;
        }
        if let Some(ids) = n.get("childIds").and_then(Value::as_array) {
            n["childIds"] = ids.iter().map(tag).collect();
        }
    }
    nodes.append(&mut inner);
}

/// Build the text from the CDP answer's `nodes`. `hands_on`: elements a person can click or write
/// in though their role does not say so.
#[must_use]
pub fn render<S: BuildHasher>(nodes: &[Value], hands_on: &HashSet<i64, S>) -> Snapshot {
    let mut by_id: HashMap<&str, &Value> = HashMap::new();
    for n in nodes {
        if let Some(id) = n.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, n);
        }
    }
    let mut snap = Snapshot::default();
    let mut lines: Vec<String> = Vec::new();
    let mut next_ref: u32 = 1;
    let Some(root) = nodes.first() else {
        return snap;
    };
    // Depth-first, children in order; an explicit stack keeps deep pages off the call stack.
    // Each entry carries the name of the nearest shown ancestor: a text that only repeats it
    // (a link's own label) adds nothing.
    // Last comes the nearest element above without a name, which its words then name.
    let mut stack: Vec<(&Value, usize, String, Option<usize>)> =
        vec![(root, 0, String::new(), None)];
    while let Some((node, depth, parent_name, mut nameless)) = stack.pop() {
        if lines.len() >= MAX_LINES {
            lines.push("… (snapshot cut: page too large)".into());
            break;
        }
        let ignored = node
            .get("ignored")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let role = value_str(node, "role");
        let name = clip(value_str(node, "name"));
        let skipped = ignored || SKIP.contains(&role) || role == "RootWebArea";
        let empty_text = role == "StaticText" && (name.is_empty() || name == parent_name);
        let backend = node.get("backendDOMNodeId").and_then(Value::as_i64);
        let hands_on = role != "RootWebArea" && backend.is_some_and(|b| hands_on.contains(&b));
        let shown = !empty_text && (!skipped || hands_on);
        let child_depth = if shown { depth + 1 } else { depth };
        if shown {
            let mut line = format!("{}- ", "  ".repeat(depth));
            if role == "StaticText" {
                let _ = write!(line, "text \"{name}\"");
                if let Some(of) = nameless.and_then(|i: usize| snap.named.get_mut(i)) {
                    let gap = if of.name.is_empty() { "" } else { " " };
                    let _ = write!(of.name, "{gap}{name}");
                }
            } else {
                let kind = if !skipped {
                    role
                } else if is_editable(node) {
                    "editable"
                } else {
                    "clickable"
                };
                line.push_str(kind);
                if !name.is_empty() {
                    let _ = write!(line, " \"{name}\"");
                }
                let value = clip(value_str(node, "value"));
                if !value.is_empty() {
                    let _ = write!(line, " value=\"{value}\"");
                }
                if role == "Iframe" && node.get("childIds").is_none_or(no_children) {
                    line.push_str(" (another site's page, not shown)");
                }
                for p in props(node) {
                    let _ = write!(line, " [{p}]");
                }
                if (hands_on || ACTIONABLE.contains(&role))
                    && let Some(backend) = backend
                {
                    snap.refs.insert(next_ref, backend);
                    let _ = write!(line, " [ref=e{next_ref}]");
                    nameless = name.is_empty().then_some(snap.named.len());
                    snap.named.push(Named {
                        n: next_ref,
                        role: kind.to_owned(),
                        name: name.clone(),
                    });
                    next_ref += 1;
                }
            }
            lines.push(line);
        }
        // A static text's children are its inline boxes: the name already says it all.
        if role == "StaticText" {
            continue;
        }
        let children: Vec<&Value> = node
            .get("childIds")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|id| by_id.get(id).copied())
            .collect();
        let pass_name = if shown { name } else { parent_name };
        for c in children.into_iter().rev() {
            stack.push((c, child_depth, pass_name.clone(), nameless));
        }
    }
    snap.text = lines.join("\n");
    snap
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, role: &str, name: &str, children: &[&str], backend: i64) -> Value {
        json!({
            "nodeId": id, "ignored": false,
            "role": { "type": "role", "value": role },
            "name": { "type": "computedString", "value": name },
            "childIds": children, "backendDOMNodeId": backend,
        })
    }

    #[test]
    fn actionable_nodes_get_refs_and_wrappers_vanish() {
        let nodes = vec![
            node("1", "RootWebArea", "Login", &["2"], 1),
            node("2", "generic", "", &["3", "4", "6"], 2),
            node("3", "heading", "Sign in", &[], 3),
            node("4", "textbox", "Email", &["5"], 4),
            node("5", "StaticText", "", &[], 5),
            node("6", "button", "Go   now", &[], 6),
        ];
        let s = render(&nodes, &HashSet::new());
        assert_eq!(
            s.text,
            "- heading \"Sign in\"\n- textbox \"Email\" [ref=e1]\n- button \"Go now\" [ref=e2]"
        );
        assert_eq!(s.refs.get(&1), Some(&4));
        assert_eq!(s.refs.get(&2), Some(&6));
    }

    #[test]
    fn nesting_is_indented_and_ignored_nodes_pass_children_through() {
        let mut ign = node("2", "generic", "", &["3"], 2);
        ign["ignored"] = json!(true);
        let nodes = vec![
            node("1", "RootWebArea", "", &["2"], 1),
            ign,
            node("3", "list", "", &["4"], 3),
            node("4", "listitem", "", &["5"], 4),
            node("5", "link", "Docs", &[], 5),
        ];
        let s = render(&nodes, &HashSet::new());
        assert_eq!(s.text, "- list\n  - listitem\n    - link \"Docs\" [ref=e1]");
    }

    #[test]
    fn a_frame_shows_under_its_iframe() {
        let mut nodes = vec![
            node("1", "RootWebArea", "", &["2", "3"], 1),
            node("2", "Iframe", "Pay", &[], 20),
            node("3", "Iframe", "Ad", &[], 30),
        ];
        let inner = vec![
            node("1", "RootWebArea", "", &["2"], 40),
            node("2", "button", "Buy", &[], 41),
        ];
        graft(&mut nodes, 20, "F", inner);
        let s = render(&nodes, &HashSet::new());
        assert_eq!(
            s.text,
            "- Iframe \"Pay\"\n  - button \"Buy\" [ref=e1]\n- Iframe \"Ad\" (another site's page, not shown)"
        );
        assert_eq!(s.refs.get(&1), Some(&41));
    }

    #[test]
    fn what_a_person_can_click_has_a_ref_whatever_its_role() {
        let nodes = vec![
            node("1", "RootWebArea", "", &["2", "4"], 1),
            node("2", "generic", "", &["3"], 2),
            node("3", "StaticText", "Archive", &[], 3),
            node("4", "row", "Order 7", &[], 4),
        ];
        let s = render(&nodes, &HashSet::from([1, 2, 4]));
        assert_eq!(
            s.text,
            "- clickable [ref=e1]\n  - text \"Archive\"\n- row \"Order 7\" [ref=e2]"
        );
        assert_eq!(s.refs.get(&1), Some(&2));
        assert_eq!(s.named[0].name, "Archive");
    }

    #[test]
    fn empty_tree_is_empty() {
        assert_eq!(render(&[], &HashSet::new()), Snapshot::default());
    }
}
