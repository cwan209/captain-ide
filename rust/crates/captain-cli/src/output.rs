//! What `capi` prints (TECH_DESIGN §10.3): the JSON envelope for agents, a plain YAML-like form for
//! people. Same shapes as the TS `capi` (`packages/cli/src/output.ts`).

use std::fmt::Write as _;
use std::io::Write;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Map, Value, json};

pub fn print_result(out: &mut dyn Write, data: &Value, as_json: bool, fields: Option<&[String]>) {
    let shown = match fields {
        Some(f) if !f.is_empty() => project(data, f),
        _ => data.clone(),
    };
    let text = if as_json {
        json!({"ok": true, "data": shown}).to_string()
    } else {
        human(&shown, "")
    };
    let _ = writeln!(out, "{text}");
}

/// Errors go to stdout under `--json` (an agent parses one stream and always finds the envelope
/// there), to stderr otherwise.
pub fn print_error(out: &mut dyn Write, err: &mut dyn Write, e: &CaptainError, as_json: bool) {
    if as_json {
        let _ = writeln!(out, "{}", json!({"ok": false, "error": e.body}));
        return;
    }
    let mut text = format!("capi: {} [{}]\n", e.body.message, e.body.code.as_str());
    if let Some(h) = &e.body.hint {
        let _ = writeln!(text, "  hint: {h}");
    }
    for i in issues_of(e.body.data.as_ref()) {
        let _ = writeln!(text, "  - {i}");
    }
    let _ = err.write_all(text.as_bytes());
}

/// What to do next, for a result an agent tends to mishandle: on stderr, so `--json` output stays
/// one envelope. A Haiku worker that had asked a question polled `capi ask list` in a sleep loop
/// (#194).
#[must_use]
pub fn next_step(method: &str, result: &Value) -> Option<String> {
    if method != "ask.create" {
        return None;
    }
    let id = result.get("ask")?.get("id")?.as_str()?;
    Some(format!(
        "next: the answer comes to you as a message. To block until then, run \
         `capi wait --any {}:answered,dismissed --timeout 90s` (exit 8 = timed out: run it again); \
         do not poll `capi ask list`.\n",
        short_id(id)
    ))
}

/// `t_<32 hex>` → `t_<last 8 hex>`, the form people see; anything else unchanged.
#[must_use]
pub fn short_id(id: &str) -> String {
    match id.split_once('_') {
        Some((p, hex)) if hex.is_ascii() && hex.len() > 8 => {
            format!("{p}_{}", &hex[hex.len() - 8..])
        }
        _ => id.to_owned(),
    }
}

/// A wait that timed out is a normal result with a cursor, not an error, but it still exits 8 so a
/// shell loop can tell it apart from "condition met" (§10.3).
#[must_use]
pub fn exit_code_for_result(result: &Value) -> i32 {
    if result.get("outcome").and_then(Value::as_str) == Some("timeout") {
        ErrorCode::Timeout.exit_code()
    } else {
        0
    }
}

fn issues_of(data: Option<&Value>) -> Vec<String> {
    let Some(issues) = data.and_then(|d| d.get("issues")).and_then(Value::as_array) else {
        return Vec::new();
    };
    issues
        .iter()
        .map(|i| {
            let path = i.get("path").and_then(Value::as_str).unwrap_or("");
            let message = i
                .get("message")
                .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_owned))
                .unwrap_or_default();
            if path.is_empty() {
                message
            } else {
                format!("{path}: {message}")
            }
        })
        .collect()
}

/// Keep only `fields` on every object inside top-level arrays (items, nodes, events…). An array
/// whose objects have none of the fields is left whole: `task tree --fields title` must not turn
/// `deps` (edges, no title) into rows of empty objects (#194).
fn project(data: &Value, fields: &[String]) -> Value {
    let pick = |o: &Value| match o {
        Value::Object(m) => Value::Object(
            fields
                .iter()
                .filter_map(|f| m.get(f).map(|v| (f.clone(), v.clone())))
                .collect(),
        ),
        v => v.clone(),
    };
    let pick_all = |a: &[Value]| {
        let any = a.iter().any(|o| {
            o.as_object()
                .is_some_and(|m| fields.iter().any(|f| m.contains_key(f)))
        });
        Value::Array(if any {
            a.iter().map(pick).collect()
        } else {
            a.to_vec()
        })
    };
    match data {
        Value::Array(a) => pick_all(a),
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Array(a) => pick_all(a),
                        v => v.clone(),
                    };
                    (k.clone(), v)
                })
                .collect::<Map<_, _>>(),
        ),
        v => v.clone(),
    }
}

fn is_nonempty_container(v: &Value) -> bool {
    match v {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => false,
    }
}

/// Readable for a person; agents use `--json`. Kept dumb on purpose: YAML-like, no colours.
#[must_use]
pub fn human(value: &Value, indent: &str) -> String {
    match value {
        Value::Null => format!("{indent}-"),
        Value::String(s) => format!("{indent}{s}"),
        // Sums of costs carry float noise (0.0064281600000000005): six decimals are plenty.
        Value::Number(n) if !n.is_i64() && !n.is_u64() => {
            let x = n.as_f64().unwrap_or_default();
            format!("{indent}{}", (x * 1e6).round() / 1e6)
        }
        Value::Bool(_) | Value::Number(_) => format!("{indent}{value}"),
        Value::Array(a) => {
            if a.is_empty() {
                return format!("{indent}(none)");
            }
            let inner_indent = format!("{indent}  ");
            a.iter()
                .map(|v| {
                    let inner = human(v, &inner_indent);
                    format!("{indent}- {}", inner.trim_start())
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        Value::Object(m) => {
            if m.is_empty() {
                return format!("{indent}(empty)");
            }
            let inner_indent = format!("{indent}  ");
            m.iter()
                .map(|(k, v)| {
                    if is_nonempty_container(v) {
                        format!("{indent}{k}:\n{}", human(v, &inner_indent))
                    } else {
                        let scalar = match v {
                            Value::String(s) if s.contains('\n') => v.to_string(),
                            _ => human(v, ""),
                        };
                        format!("{indent}{k}: {scalar}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_noise_is_rounded_away() {
        let v = json!({"costUsd": 0.006_428_160_000_000_000_5, "n": 3, "cap": 0.5});
        assert_eq!(human(&v, ""), "costUsd: 0.006428\nn: 3\ncap: 0.5");
    }

    #[test]
    fn human_form_matches_the_ts_cli() {
        let v = json!({"task": {"id": "t_1", "tags": [], "note": "a\nb", "n": 3, "x": null},
                       "items": [{"a": 1}, "s"]});
        assert_eq!(
            human(&v, ""),
            "task:\n  id: t_1\n  tags: (none)\n  note: \"a\\nb\"\n  n: 3\n  x: -\nitems:\n  - a: 1\n  - s"
        );
    }

    #[test]
    fn fields_keep_edge_arrays_whole() {
        let v = json!({"nodes": [{"title": "A", "id": 1}], "deps": [{"from": 1, "to": 2}]});
        assert_eq!(
            project(&v, &["title".into()]),
            json!({"nodes": [{"title": "A"}], "deps": [{"from": 1, "to": 2}]})
        );
    }

    #[test]
    fn ask_create_says_how_to_wait() {
        let id = "a_0123456789abcdef0123456789abcdef";
        let next = next_step("ask.create", &json!({"ask": {"id": id}})).unwrap();
        assert!(next.contains("capi wait --any a_89abcdef:answered,dismissed"));
        assert_eq!(exit_code_for_result(&json!({"outcome": "timeout"})), 8);
    }
}
