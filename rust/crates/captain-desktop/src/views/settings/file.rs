//! `config.json` as the settings page draws it beside the rows: the keys the page explains with
//! their values, everything else by name with `…` for the value, since it may hold a secret.

use serde_json::{Map, Value};

use super::Row;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// The row this line sets, lit up together with it.
    pub key: Option<&'static str>,
}

/// What stands for a value the page does not show.
pub const HIDDEN: &str = "…";

/// The file's lines, in its own order.
#[must_use]
pub fn lines(obj: &Map<String, Value>, rows: &[Row]) -> Vec<Line> {
    if obj.is_empty() {
        return vec![line(0, "{}", None)];
    }
    let known = |path: &str| rows.iter().map(|r| r.key).find(|k| *k == path);
    let mut out = vec![line(0, "{", None)];
    let last = obj.len() - 1;
    for (i, (name, v)) in obj.iter().enumerate() {
        let comma = if i < last { "," } else { "" };
        let section = rows
            .iter()
            .any(|r| r.key.split_once('.').is_some_and(|(s, _)| s == name));
        match v {
            Value::Object(m) if section && !m.is_empty() => {
                out.push(line(1, &format!("{}: {{", quoted(name)), None));
                let last = m.len() - 1;
                for (i, (sub, v)) in m.iter().enumerate() {
                    let comma = if i < last { "," } else { "" };
                    let key = known(&format!("{name}.{sub}"));
                    let path = (name.as_str(), sub.as_str());
                    let shown = models(path, v).unwrap_or_else(|| value(v, key));
                    out.push(line(2, &format!("{}: {shown}{comma}", quoted(sub)), key));
                }
                out.push(line(1, &format!("}}{comma}"), None));
            }
            v => {
                let key = known(name);
                let shown = value(v, key);
                out.push(line(1, &format!("{}: {shown}{comma}", quoted(name)), key));
            }
        }
    }
    out.push(line(0, "}", None));
    out
}

fn line(depth: usize, text: &str, key: Option<&'static str>) -> Line {
    Line {
        text: format!("{}{text}", "  ".repeat(depth)),
        key,
    }
}

/// `agents.models` is chosen above the rows, so it has none; it holds the names of models.
fn models(path: (&str, &str), v: &Value) -> Option<String> {
    let all = v.as_object().filter(|_| path == ("agents", "models"))?;
    let each = all
        .iter()
        .filter(|(_, m)| m.is_string())
        .map(|(role, m)| format!("{}: {m}", quoted(role)));
    Some(format!("{{ {} }}", each.collect::<Vec<_>>().join(", ")))
}

fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

fn value(v: &Value, key: Option<&str>) -> String {
    match (key, v) {
        (Some("mcp.servers"), Value::Object(m)) if !m.is_empty() => {
            let names = m.keys().map(|k| format!("{}: {HIDDEN}", quoted(k)));
            format!("{{ {} }}", names.collect::<Vec<_>>().join(", "))
        }
        (Some(_), Value::Array(a)) if a.iter().all(|x| !x.is_array() && !x.is_object()) => {
            let all = a.iter().map(Value::to_string);
            format!("[{}]", all.collect::<Vec<_>>().join(", "))
        }
        (_, Value::Object(m)) if m.is_empty() => "{}".to_owned(),
        (Some(_), v) if !v.is_object() && !v.is_array() => v.to_string(),
        _ => HIDDEN.to_owned(),
    }
}
