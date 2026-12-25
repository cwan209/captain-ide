//! The log of an agy session (`~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/`,
//! 1.6.4): one line for each message, answer of the model and tool call. A private format: a line
//! that doesn't fit is skipped.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::claude_code::commands_log::{MAX_COMMANDS, kept};
use crate::claude_code::tool_summary::one_line;
use crate::codex::session_log::iso;
use crate::types::{ClosingReply, SessionCommand, SessionStep, StepKind, StepTokens};
use captain_protocol::agent_log::unix_seconds;
use captain_protocol::gemini_call::{self, Call};

const REQUEST: [&str; 2] = ["<USER_REQUEST>", "</USER_REQUEST>"];

/// What one answer of the model used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub model: String,
    /// Without what came from the cache.
    pub input: u64,
    pub cached: u64,
    /// With its thoughts.
    pub output: u64,
}

#[must_use]
pub fn step_of(entry: &Value) -> Option<i64> {
    entry["step_index"].as_i64()
}

/// The words of a message, without what agy puts around them.
#[must_use]
pub fn said(entry: &Value) -> Option<&str> {
    if entry["type"] != "USER_INPUT" {
        return None;
    }
    let all = entry["content"].as_str()?;
    let inner = all.split_once(REQUEST[0]).map_or(all, |(_, rest)| rest);
    let inner = inner.rsplit_once(REQUEST[1]).map_or(inner, |(own, _)| own);
    Some(inner.trim_matches('\n'))
}

fn is_reply(entry: &Value) -> bool {
    entry["type"] == "PLANNER_RESPONSE"
}

#[must_use]
pub fn reply(entry: &Value) -> Option<Reply> {
    let count = |key: &str| entry[key].as_u64();
    Some(Reply {
        model: entry["model"].as_str().filter(|_| is_reply(entry))?.into(),
        input: count("input_tokens")?,
        cached: count("cache_read_tokens").unwrap_or(0),
        output: count("output_tokens").unwrap_or(0),
    })
}

/// Where the log of `session` is.
#[must_use]
pub fn path(env: &BTreeMap<String, String>, session: &str) -> Option<PathBuf> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if session.is_empty() || !session.chars().all(plain) {
        return None;
    }
    let home = Path::new(env.get("HOME")?);
    let own = format!(".gemini/antigravity-cli/brain/{session}/.system_generated/logs");
    Some(home.join(own).join("transcript_full.jsonl"))
}

/// Times as the rest of a report has them, with thousandths.
fn ms(time: &str) -> String {
    match time.strip_suffix('Z') {
        Some(t) if !t.contains('.') => format!("{t}.000Z"),
        _ => time.to_owned(),
    }
}

fn entries(log: &str) -> impl Iterator<Item = (Value, String)> + '_ {
    log.lines().filter_map(|l| {
        let entry: Value = serde_json::from_str(l).ok()?;
        let at = ms(entry["created_at"].as_str()?);
        Some((entry, at))
    })
}

/// The result of a tool call begins with its times.
fn time(content: &str, name: &str) -> Option<String> {
    let mut head = content.lines().take(2);
    let at = head.find_map(|l| l.strip_prefix(name)?.strip_prefix(" At: "))?;
    // In the computer's time zone, unlike the rest of the log.
    Some(iso(unix_seconds(at.trim())? * 1000))
}

fn plain(kind: StepKind, start: &str, end: &str, label: &str) -> SessionStep {
    SessionStep {
        kind,
        start: start.to_owned(),
        end: end.to_owned(),
        label: label.to_owned(),
        tool: None,
        model: None,
        tokens: None,
        ok: None,
        key: None,
    }
}

/// A call and how it ended.
struct Done {
    call: Call,
    start: String,
    end: String,
    ok: Option<bool>,
}

fn done(call: Call, entry: &Value, at: &str) -> Done {
    let content = entry["content"].as_str().unwrap_or_default();
    let code = entry["exit_code"].as_i64().map(|c| c == 0);
    let failed = matches!(entry["status"].as_str(), Some("ERROR" | "INVALID"));
    Done {
        call,
        start: time(content, "Created").unwrap_or_else(|| at.to_owned()),
        end: time(content, "Completed").unwrap_or_else(|| at.to_owned()),
        ok: if failed { Some(false) } else { code },
    }
}

/// The log in order: a message, an answer, or a call that ended.
enum Part {
    Said,
    Reply { entry: Value, calls: bool },
    Done(Done),
}

fn parts(log: &str) -> Vec<(Part, String)> {
    let mut waiting: std::collections::VecDeque<Call> = std::collections::VecDeque::new();
    let mut out = Vec::new();
    for (entry, at) in entries(log) {
        let part = if said(&entry).is_some() {
            Part::Said
        } else if is_reply(&entry) {
            let calls = entry["tool_calls"].as_array().into_iter().flatten();
            waiting = calls.filter_map(gemini_call::call).collect();
            let calls = !waiting.is_empty();
            Part::Reply { entry, calls }
        } else if entry["source"] == "MODEL"
            && let Some(call) = waiting.pop_front()
        {
            Part::Done(done(call, &entry, &at))
        } else {
            continue;
        };
        out.push((part, at));
    }
    out
}

#[must_use]
pub fn steps(log: &str) -> Vec<SessionStep> {
    let mut out = Vec::new();
    // When the next request to the model went out, and since when the session waits.
    let mut asked: Option<String> = None;
    let mut idle: Option<String> = None;
    for (part, at) in parts(log) {
        match part {
            Part::Said => {
                if let Some(from) = idle.take() {
                    out.push(plain(StepKind::Idle, &from, &at, "idle"));
                }
                asked = Some(at);
            }
            Part::Reply { entry, calls } => {
                let from = asked.take().unwrap_or_else(|| at.clone());
                let mut step = plain(StepKind::Llm, &from, &at, "model reply");
                if let Some(r) = reply(&entry) {
                    step.model = Some(r.model);
                    step.tokens = Some(StepTokens {
                        input: r.input,
                        output: r.output,
                        cache_read: r.cached,
                        ..StepTokens::default()
                    });
                }
                out.push(step);
                idle = (!calls).then_some(at);
            }
            Part::Done(d) => {
                let what = d.call.subject().map_or_else(String::new, one_line);
                let mut step = plain(StepKind::Tool, &d.start, &d.end, &what);
                step.key = (d.call.name == "Bash").then(|| format!("Bash {what}"));
                step.tool = Some(d.call.name);
                step.ok = d.ok;
                out.push(step);
                asked = Some(d.end);
            }
        }
    }
    out
}

/// The commands, whole.
#[must_use]
pub fn commands(log: &str) -> Vec<SessionCommand> {
    let ran = parts(log).into_iter().filter_map(|(part, _)| match part {
        Part::Done(d) if d.call.name == "Bash" => Some(SessionCommand {
            command: kept(d.call.subject()?),
            start: d.start,
            end: d.end,
            ok: d.ok,
        }),
        _ => None,
    });
    ran.take(MAX_COMMANDS).collect()
}

#[must_use]
pub fn closing(log: &str) -> Option<ClosingReply> {
    parts(log)
        .into_iter()
        .rev()
        .find_map(|(part, at)| match part {
            Part::Reply {
                entry,
                calls: false,
            } => {
                let text = entry["content"].as_str().filter(|t| !t.is_empty())?;
                let text = text.to_owned();
                Some(ClosingReply { text, at })
            }
            _ => None,
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const LOG: &str = concat!(
        r#"{"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-25T18:17:20Z","content":"<USER_REQUEST>\nfix\nit\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is…\n</ADDITIONAL_METADATA>"}"#,
        "\n",
        r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T18:17:25Z","model":"gemini-4-neon-high","input_tokens":200,"cache_read_tokens":1000,"output_tokens":60,"tool_calls":[{"name":"run_command","args":{"CommandLine":"make test"}},{"name":"read_file","args":{"Path":"/w/a.rs"}}]}"#,
        "\n",
        r#"{"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","exit_code":2,"created_at":"2026-12-25T18:17:25Z","content":"Created At: 2026-12-26T05:17:25+11:00\nCompleted At: 2026-12-26T05:17:29+11:00\nCommand exited with code 2."}"#,
        "\nnot json\n",
        r#"{"step_index":3,"source":"MODEL","type":"GENERIC","status":"ERROR","error":"permission check failed","created_at":"2026-12-25T18:17:29Z","content":"Created At: 2026-12-25T18:17:29Z"}"#,
        "\n",
        r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-25T18:17:33Z","model":"gemini-4-neon-high","input_tokens":300,"output_tokens":5,"content":"All done."}"#,
        "\n",
        r#"{"step_index":5,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-25T18:20:00Z","content":"more"}"#,
    );

    #[test]
    fn a_log_gives_replies_calls_and_waits() {
        let steps = steps(LOG);
        let seen: Vec<_> = steps
            .iter()
            .map(|s| {
                (
                    s.kind,
                    &s.start[14..19],
                    &s.end[14..],
                    s.label.as_str(),
                    s.ok,
                )
            })
            .collect();
        let bad = Some(false);
        assert_eq!(
            seen,
            [
                (StepKind::Llm, "17:20", "17:25.000Z", "model reply", None),
                (StepKind::Tool, "17:25", "17:29.000Z", "make test", bad),
                (StepKind::Tool, "17:29", "17:29.000Z", "/w/a.rs", bad),
                (StepKind::Llm, "17:29", "17:33.000Z", "model reply", None),
                (StepKind::Idle, "17:33", "20:00.000Z", "idle", None),
            ]
        );
        let first = steps[0].tokens.unwrap();
        assert_eq!(
            (first.input, first.cache_read, first.output),
            (200, 1000, 60)
        );
        assert_eq!(closing(LOG).unwrap().text, "All done.");
        let ran = commands(LOG);
        assert_eq!((ran.len(), ran[0].command.as_str()), (1, "make test"));
    }

    #[test]
    fn a_message_is_told_without_what_agy_adds() {
        let all: Vec<Value> = entries(LOG).map(|(e, _)| e).collect();
        assert_eq!(said(&all[0]), Some("fix\nit"));
        assert_eq!(said(all.last().unwrap()), Some("more"));
        assert_eq!(said(&all[1]), None);
    }

    #[test]
    fn a_log_is_only_looked_for_under_the_persons_home() {
        let env = BTreeMap::from([("HOME".to_owned(), "/h".to_owned())]);
        let found = path(&env, "5b98cae9-c3c8").unwrap();
        assert!(found.starts_with("/h/.gemini/antigravity-cli/brain/5b98cae9-c3c8"));
        assert_eq!(path(&env, "../../x"), None);
    }
}
