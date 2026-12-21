//! Reads a Claude Code session transcript (`~/.claude/projects/<cwd>/<session>.jsonl`) back into
//! steps for `task.report`: model replies, tool calls, sub-agents and idle gaps, with their times
//! and tokens. The transcript is Claude's private format, so every field is optional here and a
//! line that doesn't fit is skipped.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::text::{js_len, js_prefix};
use crate::types::{SessionStep, StepKind, StepTokens};

const MAX_LABEL: usize = 100;
const MAX_KEY: usize = 300;

static SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

/// Claude names a project directory after its cwd with every character other than an ASCII
/// letter or digit replaced by `-` (checked against 2.1.353: `/tmp/probe.dir_x` →
/// `-tmp-probe-dir-x`). Claude records the cwd as the OS reports it, so the caller passes the
/// resolved path (macOS `/private/tmp`, not `/tmp`).
#[must_use]
pub fn project_dir_name(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `$CLAUDE_CONFIG_DIR` when the run sets it, else `$HOME/.claude`. Sub-agents need no file of
/// their own: their totals are on the `Task`/`Agent` result in the main transcript.
#[must_use]
pub fn log_paths(env: &BTreeMap<String, String>, cwd: &str, session_ref: &str) -> Vec<PathBuf> {
    let non_empty = |k: &str| env.get(k).filter(|v| !v.is_empty());
    let base = match (non_empty("CLAUDE_CONFIG_DIR"), non_empty("HOME")) {
        (Some(dir), _) => PathBuf::from(dir),
        (None, Some(home)) => PathBuf::from(home).join(".claude"),
        (None, None) => return Vec::new(),
    };
    // A session id is a UUID; anything else must not walk out of the projects directory.
    if session_ref.is_empty()
        || !session_ref
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Vec::new();
    }
    vec![
        base.join("projects")
            .join(project_dir_name(cwd))
            .join(format!("{session_ref}.jsonl")),
    ]
}

fn one_line(text: &str, max: usize) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let flat = SPACES.as_ref().map_or_else(
        || first.to_owned(),
        |re| re.replace_all(first, " ").into_owned(),
    );
    let flat = flat.trim();
    if js_len(flat) > max {
        format!("{}…", js_prefix(flat, max - 1))
    } else {
        flat.to_owned()
    }
}

fn collapse(text: &str) -> String {
    let flat = SPACES.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, " ").into_owned(),
    );
    js_prefix(flat.trim(), MAX_KEY).to_owned()
}

fn str_at<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn is_subagent_tool(name: &str) -> bool {
    matches!(name, "Task" | "Agent")
}

/// Label and repeat key of one tool call.
fn describe_tool(name: &str, input: &Value) -> (String, Option<String>) {
    let subject = match name {
        "Bash" => str_at(input, "command"),
        "Read" | "Edit" | "Write" | "MultiEdit" => str_at(input, "file_path"),
        "NotebookEdit" => str_at(input, "notebook_path"),
        "Grep" | "Glob" => str_at(input, "pattern"),
        "WebFetch" => str_at(input, "url"),
        "WebSearch" => str_at(input, "query"),
        n if is_subagent_tool(n) => {
            str_at(input, "description").or_else(|| str_at(input, "subagent_type"))
        }
        _ => [
            "command",
            "file_path",
            "path",
            "pattern",
            "url",
            "description",
        ]
        .iter()
        .find_map(|k| str_at(input, k)),
    };
    let Some(subject) = subject else {
        return (name.to_owned(), None);
    };
    let key = match name {
        // A search is "the same" only in the same place.
        "Grep" | "Glob" => match str_at(input, "path") {
            Some(p) => format!("{name} {} in {p}", collapse(subject)),
            None => format!("{name} {}", collapse(subject)),
        },
        _ => format!("{name} {}", collapse(subject)),
    };
    let key = (!is_subagent_tool(name)).then_some(key);
    (one_line(subject, MAX_LABEL), key)
}

fn usage_tokens(usage: &Value) -> Option<StepTokens> {
    let n = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
    usage.is_object().then(|| StepTokens {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        cache_write_1h: usage
            .get("cache_creation")
            .and_then(|c| c.get("ephemeral_1h_input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
    })
}

/// Each line of a streamed reply repeats the usage seen so far: keep the largest, never add.
fn merge_max(a: Option<StepTokens>, b: Option<StepTokens>) -> Option<StepTokens> {
    match (a, b) {
        (Some(a), Some(b)) => Some(StepTokens {
            input: a.input.max(b.input),
            output: a.output.max(b.output),
            cache_read: a.cache_read.max(b.cache_read),
            cache_write: a.cache_write.max(b.cache_write),
            cache_write_1h: a.cache_write_1h.max(b.cache_write_1h),
        }),
        (a, b) => a.or(b),
    }
}

fn content_items(message: &Value) -> &[Value] {
    message
        .get("content")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// Builds steps line by line.
#[derive(Debug, Default)]
struct Reader {
    steps: Vec<SessionStep>,
    /// Model reply id → its step.
    replies: HashMap<String, usize>,
    /// `tool_use` id → its step, until its result comes.
    pending: HashMap<String, usize>,
    /// Tool names of each reply, for its label.
    reply_tools: HashMap<usize, Vec<String>>,
    reply_text: HashMap<usize, String>,
    /// Time of the last line read: a reply's request went out then.
    last_ts: Option<String>,
    /// The turn ended here with nothing running: the session waits for input from then on.
    idle_from: Option<String>,
}

impl Reader {
    fn line(&mut self, rec: &Value) {
        if rec.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(ts) = str_at(rec, "timestamp").map(str::to_owned) else {
            return;
        };
        match str_at(rec, "type") {
            Some("assistant") => self.assistant(rec, &ts),
            Some("user") => self.user(rec, &ts),
            // Attachments and system notes are part of building the next request.
            Some("attachment" | "system") => {}
            // Progress and queue lines are written while something else runs: they say nothing
            // about when the next request went out.
            _ => return,
        }
        self.last_ts = Some(ts);
    }

    fn assistant(&mut self, rec: &Value, ts: &str) {
        let Some(message) = rec.get("message") else {
            return;
        };
        let id = str_at(message, "id")
            .or_else(|| str_at(rec, "uuid"))
            .unwrap_or(ts)
            .to_owned();
        let tokens = message.get("usage").and_then(usage_tokens);
        let failed = rec.get("isApiErrorMessage").and_then(Value::as_bool) == Some(true)
            || str_at(message, "model") == Some("<synthetic>");
        let idx = if let Some(&idx) = self.replies.get(&id) {
            if let Some(step) = self.steps.get_mut(idx) {
                ts.clone_into(&mut step.end);
                step.tokens = merge_max(step.tokens, tokens);
            }
            idx
        } else {
            // Lines may be a few ms out of order (attachments written after the prompt).
            let start = match &self.last_ts {
                Some(prev) if prev.as_str() < ts => prev.clone(),
                _ => ts.to_owned(),
            };
            self.steps.push(SessionStep {
                kind: StepKind::Llm,
                start,
                end: ts.to_owned(),
                label: String::new(),
                tool: None,
                model: str_at(message, "model")
                    .filter(|m| *m != "<synthetic>")
                    .map(str::to_owned),
                tokens,
                ok: failed.then_some(false),
                key: None,
            });
            let idx = self.steps.len() - 1;
            self.replies.insert(id, idx);
            idx
        };
        let mut called_tool = false;
        for item in content_items(message) {
            match str_at(item, "type") {
                Some("tool_use") => {
                    called_tool = true;
                    self.tool_use(item, ts, idx);
                }
                Some("text") => {
                    if let Some(text) = str_at(item, "text") {
                        self.reply_text
                            .entry(idx)
                            .or_insert_with(|| one_line(text, MAX_LABEL - 8));
                    }
                }
                _ => {}
            }
        }
        if failed {
            let why = content_items(message)
                .iter()
                .find_map(|i| str_at(i, "text"))
                .or_else(|| str_at(rec, "error"))
                .unwrap_or("error");
            self.reply_text
                .insert(idx, format!("API error: {}", one_line(why, MAX_LABEL - 20)));
        }
        let stop = str_at(message, "stop_reason");
        self.idle_from = match stop {
            Some("tool_use") | None => None,
            Some(_) if called_tool || !self.pending.is_empty() => None,
            Some(_) => Some(ts.to_owned()),
        };
    }

    fn tool_use(&mut self, item: &Value, ts: &str, reply: usize) {
        let name = str_at(item, "name").unwrap_or("tool");
        let input = item.get("input").unwrap_or(&Value::Null);
        let (label, key) = describe_tool(name, input);
        self.steps.push(SessionStep {
            kind: if is_subagent_tool(name) {
                StepKind::Subagent
            } else {
                StepKind::Tool
            },
            start: ts.to_owned(),
            end: ts.to_owned(),
            label,
            tool: Some(name.to_owned()),
            model: None,
            tokens: None,
            ok: None,
            key,
        });
        let idx = self.steps.len() - 1;
        if let Some(id) = str_at(item, "id") {
            self.pending.insert(id.to_owned(), idx);
        }
        self.reply_tools
            .entry(reply)
            .or_default()
            .push(name.to_owned());
    }

    fn user(&mut self, rec: &Value, ts: &str) {
        let Some(message) = rec.get("message") else {
            return;
        };
        let results: Vec<&Value> = content_items(message)
            .iter()
            .filter(|i| str_at(i, "type") == Some("tool_result"))
            .collect();
        if results.is_empty() {
            if let Some(from) = self.idle_from.take() {
                self.steps.push(SessionStep {
                    kind: StepKind::Idle,
                    start: from,
                    end: ts.to_owned(),
                    label: "waiting for input".into(),
                    tool: None,
                    model: None,
                    tokens: None,
                    ok: None,
                    key: None,
                });
            }
            return;
        }
        // One line carries one result; `toolUseResult` belongs to it.
        let extra = rec.get("toolUseResult");
        for result in results {
            let Some(idx) = str_at(result, "tool_use_id").and_then(|id| self.pending.remove(id))
            else {
                continue;
            };
            let Some(step) = self.steps.get_mut(idx) else {
                continue;
            };
            ts.clone_into(&mut step.end);
            let errored = result.get("is_error").and_then(Value::as_bool) == Some(true);
            step.ok = Some(!errored);
            if step.kind == StepKind::Subagent {
                step.tokens = extra.and_then(|x| x.get("usage")).and_then(usage_tokens);
            }
        }
    }

    fn finish(mut self) -> Vec<SessionStep> {
        for (idx, step) in self.steps.iter_mut().enumerate() {
            if step.kind != StepKind::Llm || !step.label.is_empty() {
                continue;
            }
            step.label = match (self.reply_tools.get(&idx), self.reply_text.remove(&idx)) {
                (_, Some(text)) if text.starts_with("API error") => text,
                (Some(tools), _) => format!("→ {}", count_names(tools)),
                (None, Some(text)) if !text.is_empty() => format!("reply: {text}"),
                _ => "model reply".into(),
            };
        }
        // Stable: a reply stays before the tool calls it made at the same millisecond.
        self.steps.sort_by(|a, b| a.start.cmp(&b.start));
        self.steps
    }
}

/// "Bash ×2, Read".
fn count_names(names: &[String]) -> String {
    let mut seen: Vec<(&str, usize)> = Vec::new();
    for n in names {
        match seen.iter_mut().find(|(s, _)| *s == n) {
            Some((_, c)) => *c += 1,
            None => seen.push((n, 1)),
        }
    }
    seen.iter()
        .map(|(n, c)| {
            if *c > 1 {
                format!("{n} ×{c}")
            } else {
                (*n).to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The steps of one transcript. Never fails: unreadable lines are skipped, a tool call with no
/// result yet ends where it started with `ok: None`.
#[must_use]
pub fn steps(log: &str) -> Vec<SessionStep> {
    let mut r = Reader::default();
    for line in log.lines() {
        if let Ok(rec) = serde_json::from_str::<Value>(line) {
            r.line(&rec);
        }
    }
    r.finish()
}
