//! What `capi` prints (TECH_DESIGN §10.3): the JSON envelope for agents, a plain YAML-like form for
//! people.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Map, Value, json};

use crate::args::usage;
use crate::commands::Command;

/// Standard output that remembers a failed write: `capi task tree --json > tree.json` on a full
/// disk left half a file and said it went well (exploratory I60, 12/23).
#[derive(Debug)]
pub struct Watched<W> {
    to: W,
    failed: Option<std::io::Error>,
}

impl<W: Write> Watched<W> {
    pub fn new(to: W) -> Self {
        Self { to, failed: None }
    }

    /// What kept some of the output from being written. Not a reader that had enough (`| head`).
    pub fn failure(mut self) -> Option<std::io::Error> {
        let _ = self.flush();
        self.failed
    }

    fn note<T>(&mut self, r: std::io::Result<T>) -> std::io::Result<T> {
        if let Err(e) = &r
            && self.failed.is_none()
            && !matches!(
                e.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::Interrupted
            )
        {
            let copy = e
                .raw_os_error()
                .map_or_else(|| e.kind().into(), std::io::Error::from_raw_os_error);
            self.failed = Some(copy);
        }
        r
    }
}

impl<W: Write> Write for Watched<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let r = self.to.write(buf);
        self.note(r)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let r = self.to.flush();
        self.note(r)
    }
}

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
    for (said, i) in issues_of(e.body.data.as_ref()) {
        // The message itself says the first problem already.
        if e.body.message.ends_with(&said) {
            continue;
        }
        let _ = writeln!(text, "  - {i}");
    }
    let _ = err.write_all(clean(&text).as_bytes());
}

/// Text a task, an agent or a web page wrote can hold terminal codes, and printing them would run
/// them: colours, a cleared screen, a changed window title (exploratory testing 12/22). They show
/// as U+FFFD; `--json` output escapes them already.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => char::REPLACEMENT_CHARACTER,
            c => c,
        })
        .collect()
}

/// Makes every text in a result safe to print for a person.
pub fn printable(v: &mut Value) {
    match v {
        Value::String(s) if s.chars().any(char::is_control) => *s = clean(s),
        Value::Array(a) => a.iter_mut().for_each(printable),
        Value::Object(m) => m.values_mut().for_each(printable),
        _ => {}
    }
}

/// Every property name anywhere in a schema.
fn property_names<'a>(schema: &'a Value, out: &mut BTreeSet<&'a str>) {
    match schema {
        Value::Object(m) => {
            if let Some(Value::Object(p)) = m.get("properties") {
                out.extend(p.keys().map(String::as_str));
            }
            m.values().for_each(|v| property_names(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| property_names(v, out)),
        _ => {}
    }
}

/// Checks `--fields` against what the method can answer: a name it never has was ignored without a
/// word. All wrong is an error; some wrong gets a note, so a script that has worked goes on.
pub fn check_fields(cmd: &Command, fields: &[String]) -> Result<Option<String>, CaptainError> {
    let mut known = BTreeSet::new();
    property_names(&cmd.spec.result, &mut known);
    let wrong: Vec<&str> = fields
        .iter()
        .map(String::as_str)
        .filter(|f| !known.contains(f))
        .collect();
    if wrong.is_empty() || known.is_empty() {
        return Ok(None);
    }
    let what = format!("{} has no field {}", cmd.method, wrong.join(", "));
    if wrong.len() < fields.len() {
        return Ok(Some(format!("note: {what}")));
    }
    let known: Vec<&str> = known.into_iter().collect();
    Err(usage(what).with_hint(format!("fields: {}", known.join(", "))))
}

/// What to do next, for a result an agent tends to mishandle: on stderr, so `--json` output stays
/// one envelope. A Haiku worker that had asked a question polled `capi ask list` in a sleep loop
/// (#194).
#[must_use]
pub fn next_step(method: &str, params: &Value, result: &Value) -> Option<String> {
    // The closing text of the turn told a list just sent once more, four times in one afternoon
    // (real Claude, 12/26).
    if method == "captain.say" && params.get("prList") == Some(&Value::Bool(true)) {
        return Some(
            "next: the person has this list now, and a line for each PR you merged. In what you still say this turn, leave out all of that; with nothing else to say, reply with only \"ok\".\n".to_owned(),
        );
    }
    if method == "task.create" {
        return started_by_hand(result.get("task")?);
    }
    if method != "ask.create" {
        return None;
    }
    let ask = result.get("ask")?;
    let id = ask.get("id")?.as_str()?;
    // Told how to wait, it might stand still after all.
    if let Some(went) = ask.get("goesOnWith").and_then(Value::as_str) {
        return Some(format!(
            "next: do not wait, go on with \"{went}\". Another answer comes to you as a message.\n"
        ));
    }
    Some(format!(
        "next: the answer comes to you as a message. To block until then, run \
         `capi wait --any {}:answered,dismissed --timeout 90s` (exit 8 = timed out: run it again); \
         do not poll `capi ask list`.\n",
        short_id(id)
    ))
}

/// The scheduler leaves a top-level task that was created approved to the person: without this, one
/// made with `capi task new` sat in the list and nothing said why.
fn started_by_hand(task: &Value) -> Option<String> {
    let is = |k: &str, v: &str| task.get(k).and_then(Value::as_str) == Some(v);
    (task.get("parentId").is_some_and(Value::is_null) && is("phase", "approved")).then(|| {
        let id = short_id(task.get("id").and_then(Value::as_str).unwrap_or_default());
        format!("next: it waits for you; start an agent on it with `capi run start {id}`\n")
    })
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

/// Each problem's text, and the same after the param it is about.
fn issues_of(data: Option<&Value>) -> Vec<(String, String)> {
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
            let whole = if path.is_empty() {
                message.clone()
            } else {
                format!("{path}: {message}")
            };
            (message, whole)
        })
        .collect()
}

/// Keep only `fields` on every object inside top-level arrays (items, nodes, events…), on a single
/// object (`task get`) and on a flat answer (`status`). What has none of the fields is left whole:
/// `task tree --fields title` must not turn `deps` (edges, no title) into rows of empty objects
/// (#194).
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
    let has = |o: &Value| {
        o.as_object()
            .is_some_and(|m| fields.iter().any(|f| m.contains_key(f)))
    };
    let pick_all = |a: &[Value]| {
        let any = a.iter().any(has);
        Value::Array(if any {
            a.iter().map(pick).collect()
        } else {
            a.to_vec()
        })
    };
    match data {
        Value::Array(a) => pick_all(a),
        Value::Object(m) if has(data) && !m.values().any(is_container) => pick(data),
        // Fields of the answer itself: `whoami --fields actor`. All of them, or an empty list would
        // lose its `items` when the fields are the items'.
        Value::Object(m)
            if fields.iter().all(|f| m.contains_key(f))
                && !m.values().any(|v| match v {
                    Value::Array(a) => a.iter().any(has),
                    v => has(v),
                }) =>
        {
            pick(data)
        }
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Array(a) => pick_all(a),
                        v if has(v) => pick(v),
                        v => v.clone(),
                    };
                    (k.clone(), v)
                })
                .collect::<Map<_, _>>(),
        ),
        v => v.clone(),
    }
}

fn is_container(v: &Value) -> bool {
    v.is_array() || v.is_object()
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
                    } else if let Value::String(s) = v
                        && s.contains('\n')
                    {
                        // As it is, not with `\n` in it: 7 of 23 workers turned those back into
                        // lines themselves to read a page (guitar site, 12/25).
                        let lines: Vec<String> =
                            s.lines().map(|l| format!("{inner_indent}{l}")).collect();
                        format!("{indent}{k}: |\n{}", lines.join("\n"))
                    } else {
                        format!("{indent}{k}: {}", human(v, ""))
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
    fn human_form_is_indented_like_yaml() {
        let v = json!({"task": {"id": "t_1", "tags": [], "note": "a\nb", "n": 3, "x": null},
                       "items": [{"a": 1}, "s"]});
        assert_eq!(
            human(&v, ""),
            "task:\n  id: t_1\n  tags: (none)\n  note: |\n    a\n    b\n  n: 3\n  x: -\nitems:\n  - a: 1\n  - s"
        );
    }

    #[test]
    fn terminal_codes_in_a_text_are_not_run() {
        let mut v = json!({"items": [{"title": "\u{1b}[31mred\u{7}\u{9b}"}], "n": "a\r\nb\t中"});
        printable(&mut v);
        assert_eq!(
            v,
            json!({"items": [{"title": "\u{fffd}[31mred\u{fffd}\u{fffd}"}], "n": "a\nb\t中"})
        );
    }

    #[test]
    fn a_field_nothing_has_is_an_error() {
        let api = captain_protocol::Api::get().unwrap();
        let cmd = Command {
            path: vec!["task".into(), "get".into()],
            method: "task.get".into(),
            spec: api.method("task.get").unwrap(),
        };
        let check =
            |f: &[&str]| check_fields(&cmd, &f.iter().map(|s| (*s).into()).collect::<Vec<_>>());
        assert_eq!(check(&["title", "id"]).unwrap(), None);
        assert_eq!(check(&[]).unwrap(), None);
        assert_eq!(
            check(&["title", "nope"]).unwrap().unwrap(),
            "note: task.get has no field nope"
        );
        let e = check(&["nope"]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Usage);
        assert!(e.body.hint.unwrap().contains("title"));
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
    fn fields_pick_from_a_single_object_too() {
        let of = |v: Value| project(&v, &["version".into(), "phase".into()]);
        assert_eq!(
            of(json!({"task": {"version": 3, "brief": "long"}, "badges": {"n": 1}})),
            json!({"task": {"version": 3}, "badges": {"n": 1}})
        );
        assert_eq!(
            of(json!({"phase": "ready", "pid": 1})),
            json!({"phase": "ready"})
        );
        let list = |v: Value, f: &str| project(&v, &[f.into()]);
        let me = json!({"actor": "user", "allowedMethods": ["a"], "limits": {"n": 1}});
        assert_eq!(list(me, "actor"), json!({"actor": "user"}));
        let none = json!({"items": [], "nextCursor": null});
        assert_eq!(list(none.clone(), "id"), none);
    }

    #[test]
    fn ask_create_says_how_to_wait() {
        let id = "a_0123456789abcdef0123456789abcdef";
        let next = next_step("ask.create", &json!({}), &json!({"ask": {"id": id}})).unwrap();
        assert!(next.contains("capi wait --any a_89abcdef:answered,dismissed"));
        assert_eq!(exit_code_for_result(&json!({"outcome": "timeout"})), 8);
        let beside = json!({"ask": {"id": id, "goesOnWith": "One PR"}});
        let next = next_step("ask.create", &json!({}), &beside).unwrap();
        assert!(next.contains("go on with \"One PR\"") && !next.contains("capi wait"));
    }

    #[test]
    fn a_pr_list_is_not_to_be_told_again() {
        let said = |params: Value| next_step("captain.say", &params, &json!({"message": {}}));
        assert!(said(json!({"text": "#6", "prList": true})).is_some_and(|n| n.contains("ok")));
        assert_eq!(said(json!({"text": "#6"})), None);
    }

    #[test]
    fn a_full_disk_is_remembered_and_a_reader_that_left_is_not() {
        struct Broken(std::io::ErrorKind);
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(self.0.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let after = |kind| {
            let mut out = Watched::new(Broken(kind));
            print_result(&mut out, &json!({"a": 1}), true, None);
            out.failure().map(|e| e.kind())
        };
        let full = std::io::ErrorKind::StorageFull;
        assert_eq!(after(full), Some(full));
        assert_eq!(after(std::io::ErrorKind::BrokenPipe), None);
        assert!(Watched::new(Vec::new()).failure().is_none());
    }
}
