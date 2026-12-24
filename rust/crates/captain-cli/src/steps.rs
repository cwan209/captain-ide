//! `capi run steps` and `capi run log` as text: what an agent said, and each thing it ran with how
//! long it took, how it ended and what it printed last.

use std::fmt::Write as _;

use captain_client::report::figures::{dur, epoch_ms};
use captain_protocol::{Api, CaptainError};
use serde_json::Value;

use crate::args::GlobalOpts;
use crate::commands::Command;

/// Lines shown of an output: of one that went well its end says enough.
const WELL: usize = 3;
const BADLY: usize = 20;

/// `capi run log` prints the steps: a person or an agent wants to read what it did. Whoever names a
/// range or wants JSON gets the bytes.
pub fn instead_of(
    api: &'static Api,
    cmd: &Command,
    rest: &[String],
    globals: &GlobalOpts,
) -> Result<Command, CaptainError> {
    let id_only = matches!(rest, [id] if !id.starts_with('-'));
    let read = id_only && !globals.json && globals.fields.is_none();
    if cmd.method != "run.log" || !read {
        return Ok(cmd.clone());
    }
    let method = "run.steps";
    Ok(Command {
        path: api.cli_path(method)?,
        method: method.to_owned(),
        spec: api.method(method)?,
    })
}

/// `None` for any other method.
#[must_use]
pub fn render(method: &str, result: &Value) -> Option<String> {
    if method != "run.steps" {
        return None;
    }
    let steps = result.get("steps").and_then(Value::as_array)?;
    if steps.is_empty() {
        return Some("Nothing yet: it has said and run nothing, or its log is gone.".to_owned());
    }
    let mut out = String::new();
    if let Some(n) = result["earlier"].as_u64().filter(|n| *n > 0) {
        let _ = writeln!(out, "({n} earlier steps left out: --limit <n> shows more)");
    }
    for s in steps {
        one(&mut out, s);
    }
    out.truncate(out.trim_end().len());
    Some(out)
}

fn one(out: &mut String, s: &Value) {
    let text = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or_default();
    match text("kind") {
        "said" => {
            let _ = writeln!(out, "{}", text("text"));
        }
        "failed" => {
            let _ = writeln!(out, "ENDED ON AN ERROR: {}", text("text"));
        }
        _ => {
            let clock = text("startedAt").get(11..19).unwrap_or("--:--:--");
            let took = epoch_ms(text("startedAt")).zip(epoch_ms(text("endedAt")));
            let took = took.map(|(a, b)| format!(" in {}", dur(u64::try_from(b - a).unwrap_or(0))));
            let ok = s.get("ok").and_then(Value::as_bool);
            let ended = match (ok, s.get("exitCode").and_then(Value::as_i64)) {
                (Some(true), _) => "ok".to_owned(),
                (Some(false), Some(code)) => format!("exit code {code}"),
                (Some(false), None) => "error".to_owned(),
                (None, _) => "no result yet".to_owned(),
            };
            let what = text("what").replace('\n', "\n    ");
            let _ = writeln!(
                out,
                "{clock} {}: {what}\n  {ended}{}",
                text("tool"),
                took.unwrap_or_default()
            );
            let lines: Vec<&str> = text("out").lines().collect();
            let keep = if ok == Some(true) { WELL } else { BADLY };
            let from = lines.len().saturating_sub(keep);
            if from > 0 || s["outCut"] == true {
                let _ = writeln!(out, "  | …");
            }
            for l in &lines[from..] {
                let _ = writeln!(out, "  | {l}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_command_reads_with_its_time_its_end_and_its_last_lines() {
        let long: Vec<String> = (1..=9).map(|n| format!("line {n}")).collect();
        let r = json!({"earlier": 2, "steps": [
            {"kind": "said", "text": "I run the tests."},
            {"kind": "ran", "tool": "Bash", "what": "make test", "ok": true,
             "startedAt": "2026-12-24T06:00:00.000Z", "endedAt": "2026-12-24T06:07:05.000Z",
             "out": long.join("\n")},
            {"kind": "ran", "tool": "Bash", "what": "make lint", "ok": false, "exitCode": 2,
             "startedAt": "2026-12-24T06:08:00.000Z", "endedAt": "2026-12-24T06:08:03.000Z",
             "out": "no such target"},
            {"kind": "ran", "tool": "Read", "what": "/w/a", "startedAt": "2026-12-24T06:09:00.000Z"}
        ]});
        assert_eq!(
            render("run.steps", &r).unwrap(),
            "(2 earlier steps left out: --limit <n> shows more)\nI run the tests.\n06:00:00 Bash: make test\n  ok in 7m05s\n  | …\n  | line 7\n  | line 8\n  | line 9\n06:08:00 Bash: make lint\n  exit code 2 in 3s\n  | no such target\n06:09:00 Read: /w/a\n  no result yet"
        );
        assert_eq!(render("run.get", &r), None);
    }

    #[test]
    fn a_range_or_json_still_gets_the_bytes() {
        let api = Api::get().unwrap();
        let goes = |method: &str, words: &[&str], json: bool| {
            let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            let globals = GlobalOpts {
                json,
                ..GlobalOpts::default()
            };
            let cmd = Command {
                path: api.cli_path(method).unwrap(),
                method: method.to_owned(),
                spec: api.method(method).unwrap(),
            };
            instead_of(api, &cmd, &words, &globals).unwrap().method
        };
        assert_eq!(goes("run.log", &["r_1"], false), "run.steps");
        assert_eq!(goes("run.log", &["r_1", "--offset", "0"], false), "run.log");
        assert_eq!(goes("run.log", &["r_1"], true), "run.log");
        assert_eq!(goes("run.screen", &["r_1"], false), "run.screen");
    }
}
