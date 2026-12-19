//! Headless runs (trial variants, verifiers) have no terminal: their log is Claude's stream-json,
//! one JSON event a line. Relayed or replayed as bytes it reads as raw JSON (M5 Mac mini
//! acceptance 12/19), so the agent pane shows such a run as text instead: what the agent said, the
//! tools it called, and how it ended. Read-only: a headless run takes messages through the task.

use std::io::Write as _;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::{CallOptions, Connection, Env};
use captain_mux::render::{Frame, diff};
use captain_mux::screen::Screen;
use captain_protocol::CaptainError;
use crossterm::terminal;
use serde_json::{Map, Value, json};

use crate::app::connect;
use crate::local::attach::{Input, Tty};

/// How much of the log is read at once, and how much of an old one is shown.
const CHUNK: u64 = 256 * 1024;
/// How often a live headless run's log is read again.
const POLL: Duration = Duration::from_millis(700);
/// Lines kept for a redraw at a new size.
const KEEP: usize = 2000;
/// Where a tool call's argument or a tool's answer is cut.
const CUT: usize = 160;

/// Whether `run` streams JSON rather than drawing a terminal: a verifier or a trial variant is
/// always headless (§11, §21.2); anything else is told by its log's first bytes.
pub fn is_stream(conn: &Connection, run: &str) -> bool {
    let r = conn
        .call("run.get", &json!({"id": run}), &CallOptions::default())
        .ok();
    let r = r.as_ref().and_then(|r| r.get("run"));
    let role = r.and_then(|r| r.get("role")).and_then(Value::as_str);
    let trial = r
        .and_then(|r| r.get("trialId"))
        .is_some_and(|t| !t.is_null());
    if role == Some("verifier") || trial {
        return true;
    }
    read(conn, run, 0, 512).is_ok_and(|(head, _)| looks_like_stream(&head))
}

/// The first line of `log` is a JSON object with a `type`, as every stream-json event is.
#[must_use]
pub fn looks_like_stream(log: &[u8]) -> bool {
    let start = log.iter().position(|b| !b.is_ascii_whitespace());
    let Some(rest) = start.and_then(|i| log.get(i..)) else {
        return false;
    };
    if rest.first() != Some(&b'{') {
        return false;
    }
    let line = rest.split(|b| *b == b'\n').next().unwrap_or_default();
    // A head cut mid-line is still a stream when it starts like one.
    serde_json::from_slice::<Value>(line).map_or_else(
        |_| line.len() >= 9 && line.starts_with(b"{\"type\":"),
        |v| v.get("type").is_some(),
    )
}

/// Readable lines for whole events in `log`. `cut_start`: the log was read from the middle, so
/// its first line is a piece of an event and is dropped.
#[must_use]
pub fn to_text(log: &[u8], cut_start: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut lines = log.split(|b| *b == b'\n');
    if cut_start {
        let _ = lines.next();
    }
    for raw in lines {
        let raw = String::from_utf8_lossy(raw);
        let raw = raw.trim();
        if raw.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(raw) {
            Ok(v) if v.is_object() => out.extend(event_lines(&v)),
            // stderr and anything else a headless agent prints: as it is.
            _ => out.push(raw.to_owned()),
        }
    }
    out
}

fn event_lines(v: &Value) -> Vec<String> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    match s("type") {
        "system" if s("subtype") == "init" => {
            vec![dim(&format!("── 开始 · {} ──", s("model")))]
        }
        "assistant" => content(v)
            .iter()
            .flat_map(|c| match c.get("type").and_then(Value::as_str) {
                Some("text") => c
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .lines()
                    .map(str::to_owned)
                    .collect(),
                Some("tool_use") => vec![tool_call(c)],
                _ => Vec::new(),
            })
            .collect(),
        "user" => {
            if let Some(text) = v
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_str)
            {
                return vec![format!("\x1b[1m> {}\x1b[0m", cut(text))];
            }
            content(v)
                .iter()
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("tool_result"))
                .map(tool_result)
                .collect()
        }
        "result" => {
            let mut parts = vec![
                if v.get("is_error").and_then(Value::as_bool) == Some(true) {
                    format!("出错结束（{}）", s("subtype"))
                } else {
                    "结束".to_owned()
                },
            ];
            if let Some(c) = v.get("total_cost_usd").and_then(Value::as_f64) {
                parts.push(format!("${c:.2}"));
            }
            if let Some(n) = v.get("num_turns").and_then(Value::as_u64) {
                parts.push(format!("{n} 轮"));
            }
            vec![dim(&format!("── {} ──", parts.join(" · ")))]
        }
        _ => Vec::new(),
    }
}

fn content(v: &Value) -> Vec<Value> {
    v.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// `→ Bash  git status`: the tool and the one argument that says what it does.
fn tool_call(c: &Value) -> String {
    let name = c.get("name").and_then(Value::as_str).unwrap_or("tool");
    let empty = Map::new();
    let input = c.get("input").and_then(Value::as_object).unwrap_or(&empty);
    let what = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "description",
        "prompt",
    ]
    .iter()
    .find_map(|k| input.get(*k).and_then(Value::as_str))
    .map(str::to_owned)
    .or_else(|| input.values().find_map(|v| v.as_str().map(str::to_owned)))
    .unwrap_or_default();
    format!("\x1b[36m→ {name}\x1b[0m  {}", cut(&what))
}

/// The first line of a tool's answer, red when it failed.
fn tool_result(c: &Value) -> String {
    let text = match c.get("content") {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let n = text.lines().count();
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let more = if n > 1 {
        format!("（共 {n} 行）")
    } else {
        String::new()
    };
    if c.get("is_error").and_then(Value::as_bool) == Some(true) {
        format!("\x1b[31m  ✗ {}{more}\x1b[0m", cut(first))
    } else {
        dim(&format!("  ↳ {}{more}", cut(first)))
    }
}

fn cut(s: &str) -> String {
    let one = s.replace(['\n', '\r'], " ");
    if one.chars().count() <= CUT {
        return one;
    }
    let mut t: String = one.chars().take(CUT).collect();
    t.push('…');
    t
}

fn dim(s: &str) -> String {
    format!("\x1b[2m{s}\x1b[0m")
}

/// `limit` bytes of the run's log from `offset`, and the log's whole size.
fn read(
    conn: &Connection,
    run: &str,
    offset: u64,
    limit: u64,
) -> Result<(Vec<u8>, u64), CaptainError> {
    let r = conn.call(
        "run.log",
        &json!({"id": run, "offset": offset, "limit": limit}),
        &CallOptions::default(),
    )?;
    let size = r.get("size").and_then(Value::as_u64).unwrap_or(0);
    let data = r.get("data").and_then(Value::as_str).unwrap_or_default();
    Ok((STANDARD.decode(data).unwrap_or_default(), size))
}

/// The tail of a stream log, as text: what a replay of a headless run shows.
pub fn tail_text(conn: &Connection, run: &str) -> Result<Vec<String>, CaptainError> {
    let (_, size) = read(conn, run, 0, 1)?;
    let from = size.saturating_sub(CHUNK);
    let (bytes, _) = read(conn, run, from, CHUNK)?;
    Ok(to_text(&bytes, from > 0))
}

/// The lines written onto a screen the size of the pane, so the newest are at the bottom.
#[must_use]
pub fn screen_of(lines: &[String], cols: u16, rows: u16) -> Screen {
    let mut s = Screen::new(cols.max(1), rows.max(1), 0);
    for l in lines {
        let _ = s.write(l.as_bytes());
        let _ = s.write(b"\r\n");
    }
    s
}

/// Follows a live headless run as text until it ends (`Some(true)`: look again), the pane is
/// pointed elsewhere (`Some(true)`) or input closes (`None`).
pub fn follow(env: &Env, tty: &Tty, run: &str) -> Option<bool> {
    let Ok(conn) = connect(env) else {
        return tty.idle(POLL).then_some(true);
    };
    let mut lines = tail_text(&conn, run).unwrap_or_default();
    let mut offset = read(&conn, run, 0, 1).map_or(0, |(_, s)| s);
    // A piece of an event read before the rest of it was written.
    let mut partial: Vec<u8> = Vec::new();
    let mut prev: Option<Frame> = None;
    let head = format!("headless 运行 {}（整理成文字，只读）", short(run));
    loop {
        let (cols, rows) = terminal::size().unwrap_or((80, 24));
        let screen = screen_of(&lines, cols, rows.saturating_sub(2));
        let (frame, _) = super::replay::render(
            &screen,
            &head,
            "headless 运行不收键盘输入：在任务页给它发消息",
            cols,
            rows,
        );
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b[?25l{}", diff(prev.as_ref(), &frame));
        let _ = out.flush();
        prev = Some(frame);
        match tty.next(POLL) {
            Some(Input::Eof) => return None,
            Some(Input::Retarget) => return Some(true),
            Some(Input::Resize) => prev = None,
            Some(_) => {}
            None => {
                if let Ok((bytes, size)) = read(&conn, run, offset, CHUNK) {
                    offset = offset
                        .saturating_add(bytes.len() as u64)
                        .min(size.max(offset));
                    partial.extend_from_slice(&bytes);
                    if let Some(end) = partial.iter().rposition(|b| *b == b'\n') {
                        let whole: Vec<u8> = partial.drain(..=end).collect();
                        lines.extend(to_text(&whole, false));
                        let over = lines.len().saturating_sub(KEEP);
                        lines.drain(..over);
                    }
                }
                let ended = conn
                    .call("run.get", &json!({"id": run}), &CallOptions::default())
                    .ok()
                    .and_then(|r| r.get("run").and_then(|r| r.get("endedAt")).cloned())
                    .is_some_and(|e| !e.is_null());
                if ended {
                    return Some(true);
                }
            }
        }
    }
}

fn short(run: &str) -> &str {
    run.get(..10).unwrap_or(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = concat!(
        r#"{"type":"system","subtype":"init","model":"claude-sonnet","session_id":"s"}"#,
        "\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking at the repo.\nThen I'll commit."},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"git status","description":"status"}}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"On branch x\nnothing to commit"}]}}"#,
        "\n",
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":[{"type":"text","text":"permission denied"}]}]}}"#,
        "\n",
        r#"{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.2,"num_turns":3}"#,
        "\n",
        "warning: something on stderr\n",
    );

    fn plain(lines: &[String]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                let mut s = String::new();
                let mut esc = false;
                for ch in l.chars() {
                    match (esc, ch) {
                        (false, '\x1b') => esc = true,
                        (true, 'm') => esc = false,
                        (true, _) => {}
                        (false, c) => s.push(c),
                    }
                }
                s
            })
            .collect()
    }

    #[test]
    fn stream_json_reads_as_text() {
        assert!(looks_like_stream(LOG.as_bytes()));
        assert!(!looks_like_stream(b"\x1b[2J$ claude\r\n"));
        assert!(!looks_like_stream(b""));
        assert_eq!(
            plain(&to_text(LOG.as_bytes(), false)),
            [
                "── 开始 · claude-sonnet ──",
                "Looking at the repo.",
                "Then I'll commit.",
                "→ Bash  git status",
                "  ↳ On branch x（共 2 行）",
                "  ✗ permission denied",
                "── 结束 · $0.20 · 3 轮 ──",
                "warning: something on stderr",
            ]
        );
    }

    #[test]
    fn a_tail_read_from_the_middle_drops_the_cut_event() {
        let cut = &LOG[20..];
        let text = plain(&to_text(cut.as_bytes(), true));
        assert_eq!(
            text.first().map(String::as_str),
            Some("Looking at the repo.")
        );
        assert!(text.iter().all(|l| !l.contains("{\"")), "{text:?}");
    }

    #[test]
    fn long_arguments_are_cut() {
        let long = "x".repeat(500);
        let c = json!({"type": "tool_use", "name": "Write", "input": {"file_path": long}});
        let l = plain(&[tool_call(&c)]).concat();
        assert!(l.ends_with('…') && l.chars().count() < 200, "{l}");
    }
}
