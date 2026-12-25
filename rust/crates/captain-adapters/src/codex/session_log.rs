//! Reads the log of a Codex session (`$CODEX_HOME/sessions/<y>/<m>/<d>/rollout-<time>-<id>.jsonl`,
//! 0.180.0) back into steps for `task.report`. A private format: a line that doesn't fit is skipped.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

use super::permissions::codex_home;
use crate::claude_code::commands_log::{MAX_COMMANDS, kept};
use crate::claude_code::tool_summary::one_line;
use crate::types::{ClosingReply, SessionCommand, SessionStep, StepKind, StepTokens};

const DAY_MS: i64 = 86_400_000;

/// Year, month and day of a day since 1970 (Howard Hinnant's `civil_from_days`).
const fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let day = of_year - (153 * m + 2) / 5 + 1;
    let next = if month <= 2 { 1 } else { 0 };
    (year + era * 400 + next, month, day)
}

pub(crate) fn iso(ms: i64) -> String {
    let (y, m, d) = civil(ms.div_euclid(DAY_MS));
    let t = ms.rem_euclid(DAY_MS);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        t / 3_600_000,
        t / 60_000 % 60,
        t / 1_000 % 60,
        t % 1_000
    )
}

/// The folders the log can be in: that of the day the session began, which its id (a UUID of
/// version 7) starts with, and in the person's time zone maybe the day before or after.
pub(super) fn dirs(env: &BTreeMap<String, String>, session_ref: &str) -> Vec<PathBuf> {
    let began = session_ref
        .split_once('-')
        .and_then(|(high, rest)| Some(format!("{high}{}", rest.split_once('-')?.0)))
        .and_then(|hex| i64::from_str_radix(&hex, 16).ok());
    let (Some(home), Some(ms)) = (codex_home(env), began) else {
        return Vec::new();
    };
    [0, -1, 1]
        .map(|off| {
            let (y, m, d) = civil(ms.div_euclid(DAY_MS) + off);
            home.join(format!("sessions/{y:04}/{m:02}/{d:02}"))
        })
        .to_vec()
}

fn tokens(usage: &Value) -> StepTokens {
    let n = |k: &str| usage[k].as_u64().unwrap_or(0);
    let (cache_read, cache_write) = (n("cached_input_tokens"), n("cache_write_input_tokens"));
    StepTokens {
        // Codex counts what the cache gave among the input.
        input: n("input_tokens").saturating_sub(cache_read + cache_write),
        output: n("output_tokens"),
        cache_read,
        cache_write,
        cache_write_1h: 0,
    }
}

/// A command, a changed file or a call to another tool; `None` for what is said.
fn tool(payload: &Value, ts: &str) -> Option<SessionStep> {
    let item = &payload["item"];
    let kind = item["type"].as_str()?;
    let (name, subject) = match kind {
        "UserMessage" | "AgentMessage" | "Reasoning" | "Plan" => return None,
        "CommandExecution" => ("Bash", item["command"].as_array()?.last()?.as_str()?),
        "FileChange" => ("Edit", "files"),
        "McpToolCall" => ("MCP", item["tool"].as_str().unwrap_or(kind)),
        other => (other, other),
    };
    let start = payload["started_at_ms"].as_i64();
    let ran = item["duration"]["secs"].as_i64().map(|s| s * 1_000);
    let end = payload["completed_at_ms"].as_i64();
    // A command's own start is not told, but how long it ran.
    let start = match (start, end, ran) {
        (Some(s), Some(e), Some(ran)) => Some(s.min(e - ran)),
        (s, ..) => s,
    };
    Some(SessionStep {
        kind: StepKind::Tool,
        start: start.map_or_else(|| ts.to_owned(), iso),
        end: end.map_or_else(|| ts.to_owned(), iso),
        label: one_line(subject),
        tool: Some(name.to_owned()),
        model: None,
        tokens: None,
        ok: item["exit_code"].as_i64().map(|c| c == 0),
        key: (name == "Bash").then(|| format!("Bash {}", one_line(subject))),
    })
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

fn records(log: &str) -> impl Iterator<Item = (Value, String)> + '_ {
    log.lines().filter_map(|l| {
        let rec: Value = serde_json::from_str(l).ok()?;
        let ts = rec["timestamp"].as_str()?.to_owned();
        Some((rec, ts))
    })
}

pub(super) fn steps(log: &str) -> Vec<SessionStep> {
    let mut out = Vec::new();
    // When the next request to the model went out, and since when the session waits.
    let mut asked: Option<String> = None;
    let mut idle: Option<String> = None;
    for (rec, ts) in records(log) {
        let p = &rec["payload"];
        match (rec["type"].as_str(), p["type"].as_str()) {
            (Some("token_usage_record"), _) => {
                let from = asked.take().unwrap_or_else(|| ts.clone());
                let mut step = plain(StepKind::Llm, &from, &ts, "model reply");
                step.model = p["model"].as_str().map(str::to_owned);
                step.tokens = Some(tokens(&p["usage"]));
                out.push(step);
            }
            (_, Some("task_started")) => {
                if let Some(from) = idle.take() {
                    out.push(plain(StepKind::Idle, &from, &ts, "idle"));
                }
                asked = Some(ts);
            }
            (_, Some("custom_tool_call_output" | "function_call_output")) => asked = Some(ts),
            (_, Some("task_complete" | "turn_aborted")) => {
                idle = Some(ts);
                asked = None;
            }
            (_, Some("item_completed")) => out.extend(tool(p, &ts)),
            _ => {}
        }
    }
    out.sort_by(|a, b| a.start.cmp(&b.start));
    out
}

/// The commands, whole. Codex logs one when it has ended.
pub(super) fn commands(log: &str) -> Vec<SessionCommand> {
    records(log)
        .filter(|(rec, _)| rec["payload"]["type"] == "item_completed")
        .filter_map(|(rec, ts)| {
            let step = tool(&rec["payload"], &ts)?;
            let item = &rec["payload"]["item"];
            Some(SessionCommand {
                start: step.start,
                end: step.end,
                command: kept(item["command"].as_array()?.last()?.as_str()?),
                ok: step.ok,
            })
        })
        .take(MAX_COMMANDS)
        .collect()
}

pub(super) fn closing(log: &str) -> Option<ClosingReply> {
    let mut last = None;
    for (rec, at) in records(log) {
        let p = &rec["payload"];
        if p["type"] == "task_complete"
            && let Some(text) = p["last_agent_message"].as_str().filter(|t| !t.is_empty())
        {
            let text = text.to_owned();
            last = Some(ClosingReply { text, at });
        }
    }
    last
}

/// Why the last turn failed; `None` where it goes on, or ended well.
pub(super) fn failed(log: &str) -> Option<String> {
    let ends = |rec: &Value| {
        let kind = rec["payload"]["type"].as_str();
        matches!(
            kind,
            Some("task_started" | "task_complete" | "turn_aborted")
        )
    };
    let (last, _) = records(log).filter(|(rec, _)| ends(rec)).last()?;
    let said = last["payload"]["error"]["message"].as_str()?;
    Some(said.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const LOG: &str = concat!(
        r#"{"timestamp":"2026-12-25T07:19:32.727Z","type":"event_msg","payload":{"type":"task_started"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-25T07:19:40.798Z","type":"token_usage_record","payload":{"model":"gpt-6.2-sol","usage":{"input_tokens":1200,"cached_input_tokens":1000,"cache_write_input_tokens":0,"output_tokens":50}}}"#,
        "\n",
        r#"{"timestamp":"2026-12-25T07:19:52.916Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"CommandExecution","command":["/bin/bash","-lc","cargo test"],"exit_code":101,"duration":{"secs":12,"nanos":0}},"started_at_ms":1798183192915,"completed_at_ms":1798183192916}}"#,
        "\nnot json\n",
        r#"{"timestamp":"2026-12-25T07:19:52.931Z","type":"response_item","payload":{"type":"custom_tool_call_output"}}"#,
        "\n",
        r#"{"timestamp":"2026-12-25T07:19:55.958Z","type":"token_usage_record","payload":{"model":"gpt-6.2-sol","usage":{"input_tokens":1300,"output_tokens":5}}}"#,
        "\n",
        r#"{"timestamp":"2026-12-25T07:19:55.971Z","type":"event_msg","payload":{"type":"task_complete","last_agent_message":"All done."}}"#,
        "\n",
        r#"{"timestamp":"2026-12-25T07:21:00.000Z","type":"event_msg","payload":{"type":"task_started"}}"#,
    );

    #[test]
    fn only_the_last_turn_can_have_failed() {
        let line = |payload: &str| {
            format!(
                r#"{{"timestamp":"2026-12-25T14:32:02.619Z","type":"event_msg","payload":{payload}}}"#
            ) + "\n"
        };
        let started = line(r#"{"type":"task_started"}"#);
        let error = line(
            r#"{"type":"task_complete","last_agent_message":null,"error":{"message":"high demand","codex_error_info":"internal_server_error"}}"#,
        );
        let well = line(r#"{"type":"task_complete","last_agent_message":"Done.","error":null}"#);
        let noise = line(r#"{"type":"token_count"}"#);
        let of = |parts: &[&String]| {
            let log: String = parts.iter().map(|s| s.as_str()).collect();
            failed(&log)
        };
        assert_eq!(
            of(&[&started, &error, &noise]).as_deref(),
            Some("high demand")
        );
        assert_eq!(of(&[&started, &error, &started, &noise]), None);
        assert_eq!(of(&[&started, &error, &started, &well]), None);
        // The end of a log can begin in the middle of a line.
        assert_eq!(
            failed(&format!("ype\":1}}}}\n{error}")).as_deref(),
            Some("high demand")
        );
        assert_eq!(failed(""), None);
    }

    #[test]
    fn a_log_gives_replies_commands_and_waits() {
        let steps = steps(LOG);
        let seen: Vec<_> = steps
            .iter()
            .map(|s| (s.kind, s.start.as_str(), s.label.as_str(), s.ok))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    StepKind::Llm,
                    "2026-12-25T07:19:32.727Z",
                    "model reply",
                    None
                ),
                (
                    StepKind::Tool,
                    "2026-12-25T07:19:40.916Z",
                    "cargo test",
                    Some(false)
                ),
                (
                    StepKind::Llm,
                    "2026-12-25T07:19:52.931Z",
                    "model reply",
                    None
                ),
                (StepKind::Idle, "2026-12-25T07:19:55.971Z", "idle", None),
            ]
        );
        let first = steps[0].tokens.unwrap();
        assert_eq!(
            (first.input, first.cache_read, first.output),
            (200, 1000, 50)
        );
        assert_eq!(closing(LOG).unwrap().text, "All done.");
        let ran = commands(LOG);
        assert_eq!((ran.len(), ran[0].ok), (1, Some(false)));
        assert_eq!(ran[0].command, "cargo test");
    }

    #[test]
    fn a_sessions_id_says_which_day_it_began() {
        let env = BTreeMap::from([("CODEX_HOME".to_owned(), "/c".to_owned())]);
        let found = dirs(&env, "01a2ac11-b9f1-7a41-b0b5-e541c1058fb7");
        assert_eq!(found[0], PathBuf::from("/c/sessions/2026/12/25"));
        assert_eq!(found[2], PathBuf::from("/c/sessions/2026/12/26"));
        assert!(dirs(&env, "../../x").is_empty());
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
    }
}
