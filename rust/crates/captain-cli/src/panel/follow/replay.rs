//! The agent pane on a node whose runs have all ended: the last one, read-only (TECH_DESIGN §5.3,
//! DECISIONS §4 "finished runs are read-only replays"). It draws the run's final keyframe under a
//! header naming the run, ←/→ step through its earlier keyframes, and the pane goes live again by
//! itself once a run starts. Nothing typed here reaches the ended run: a line typed and sent starts a
//! new agent, as on a node that never ran.

use std::io::Write as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::{CallOptions, Connection, Env};
use captain_mux::layout::Rect;
use captain_mux::render::{Col, FCell, Frame, Style, diff, draw_pane};
use captain_mux::screen::Screen;
use captain_protocol::CaptainError;
use crossterm::terminal;
use serde_json::{Value, json};

use crate::app::connect;
use crate::local::attach::{Input, Tty, Typed, edit_line};
use crate::panel::model::{ago, unix_seconds};

/// A run that ended, as the header names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Past {
    pub id: String,
    pub model: String,
    pub state: String,
    pub ended_at: String,
}

/// How much of a log is replayed when the run left no keyframe to start from (`run.log`'s cap).
const LOG_TAIL: u64 = 1024 * 1024;

/// How often the replay looks for a run that started.
const POLL: Duration = Duration::from_secs(2);

/// The newest ended run of `task`, if it has one.
pub fn last_ended(conn: &Connection, task: &str) -> Result<Option<Past>, CaptainError> {
    let r = conn.call(
        "run.list",
        &json!({"taskId": task, "limit": 20}),
        &CallOptions::default(),
    )?;
    Ok(pick_ended(&r))
}

/// `run` if it ended, with its task: what a pane pinned to that run replays.
pub fn ended_run(conn: &Connection, run: &str) -> Result<Option<(String, Past)>, CaptainError> {
    let r = conn.call("run.get", &json!({"id": run}), &CallOptions::default())?;
    let Some(r) = r.get("run") else {
        return Ok(None);
    };
    let task = r
        .get("taskId")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let list = json!({"items": [r]});
    Ok(pick_ended(&list).map(|p| (task, p)))
}

/// `run.list` comes newest first; the first item with an end is the one to replay.
fn pick_ended(list: &Value) -> Option<Past> {
    let items = list.get("items").and_then(Value::as_array)?;
    items.iter().find_map(|r| {
        let s = |k: &str| {
            r.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let ended_at = r.get("endedAt").and_then(Value::as_str)?.to_owned();
        Some(Past {
            id: s("id"),
            model: s("model"),
            state: s("state"),
            ended_at,
        })
    })
}

fn keyframe_offsets(conn: &Connection, run: &str) -> Vec<u64> {
    conn.call(
        "run.keyframes",
        &json!({"id": run}),
        &CallOptions::default(),
    )
    .ok()
    .and_then(|r| r.get("keyframes").and_then(Value::as_array).cloned())
    .unwrap_or_default()
    .iter()
    .filter_map(|k| k.get("offset").and_then(Value::as_u64))
    .collect()
}

/// Log bytes from `offset` to its end, at most [`LOG_TAIL`] of them (the last ones).
fn log_from(conn: &Connection, run: &str, offset: u64) -> Result<Vec<u8>, CaptainError> {
    let none = CallOptions::default();
    let head = conn.call(
        "run.log",
        &json!({"id": run, "offset": 0, "limit": 1}),
        &none,
    )?;
    let size = head.get("size").and_then(Value::as_u64).unwrap_or(0);
    let from = offset.max(size.saturating_sub(LOG_TAIL));
    if from >= size {
        return Ok(Vec::new());
    }
    let r = conn.call(
        "run.log",
        &json!({"id": run, "offset": from, "limit": LOG_TAIL}),
        &none,
    )?;
    let data = r.get("data").and_then(Value::as_str).unwrap_or_default();
    Ok(STANDARD.decode(data).unwrap_or_default())
}

/// The run's screen at keyframe `at` (the last one also gets any log written after it), or, with no
/// keyframes, its log's tail replayed at the pane's size.
fn load(
    conn: &Connection,
    run: &str,
    offsets: &[u64],
    at: Option<usize>,
    size: (u16, u16),
) -> Result<Screen, CaptainError> {
    let Some((i, &offset)) = at.and_then(|i| offsets.get(i).map(|o| (i, o))) else {
        let log = log_from(conn, run, 0)?;
        if super::stream::looks_like_stream(&log) {
            // A headless run: its log is stream-json, shown as text (the tail may start mid-line).
            let cut = log.first() != Some(&b'{');
            let lines = super::stream::to_text(&log, cut);
            return Ok(super::stream::screen_of(&lines, size.0, size.1));
        }
        let mut s = Screen::new(size.0.max(1), size.1.max(1), 0);
        let _ = s.write(&log);
        return Ok(s);
    };
    let r = conn.call(
        "run.keyframe",
        &json!({"id": run, "at": offset}),
        &CallOptions::default(),
    )?;
    let k = r.get("keyframe").cloned().unwrap_or(Value::Null);
    let dim = |f: &str| {
        k.get(f)
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
    };
    let (Some(cols), Some(rows), Some(data)) = (
        dim("cols"),
        dim("rows"),
        k.get("data").and_then(Value::as_str),
    ) else {
        let mut s = Screen::new(size.0.max(1), size.1.max(1), 0);
        let _ = s.write(format!("关键帧 {offset} 不见了。").as_bytes());
        return Ok(s);
    };
    let mut s = Screen::new(cols, rows, 0);
    let _ = s.write(data.as_bytes());
    if i + 1 == offsets.len() {
        let _ = s.write(&log_from(conn, run, offset)?);
    }
    Ok(s)
}

/// The header naming what is on screen: a replay, of which run, and where in it.
fn header(run: &Past, step: Option<(usize, usize)>, now_s: i64) -> String {
    let mut parts = vec!["回放（只读）".to_owned()];
    if !run.model.is_empty() {
        parts.push(run.model.clone());
    }
    parts.push(run.state.clone());
    if let Some(at) = unix_seconds(&run.ended_at) {
        parts.push(format!("结束于 {}", ago(now_s - at)));
    }
    parts.push(match step {
        Some((i, n)) => format!("关键帧 {}/{n}  ←/→ 翻看", i + 1),
        None => "没有关键帧，只有日志末尾".to_owned(),
    });
    parts.join(" · ")
}

/// How far a chunk of keys steps: -1 per ←, +1 per → (normal and application cursor modes). Keys
/// typed fast arrive as one chunk; anything else in it makes it typing, not stepping.
fn step_key(mut b: &[u8]) -> Option<isize> {
    let mut d = 0;
    while !b.is_empty() {
        let (key, rest) = b.split_at_checked(3)?;
        match key {
            b"\x1b[D" | b"\x1bOD" => d -= 1,
            b"\x1b[C" | b"\x1bOC" => d += 1,
            _ => return None,
        }
        b = rest;
    }
    (d != 0).then_some(d)
}

/// Header on the first row, the run's screen below it, the prompt on the last. A screen taller than
/// the room shows its bottom-most text: where an agent's last words are. Returns the frame and the
/// prompt's end column, for the cursor.
pub(super) fn render(
    screen: &Screen,
    head: &str,
    prompt: &str,
    cols: u16,
    rows: u16,
) -> (Frame, u16) {
    let mut f = Frame::new(cols, rows);
    // A quiet grey: a replay is not a warning (colour rules, Luke 12/20).
    let bar = Style {
        fg: Col::Idx(252),
        bg: Col::Idx(238),
        attrs: 0,
    };
    f.text(0, 0, &" ".repeat(usize::from(cols)), bar);
    f.text(0, 0, head, bar);
    if rows < 3 {
        return (f, 0);
    }
    let (sc, sr) = screen.size();
    let mut src = Frame::new(sc, sr);
    draw_pane(
        &mut src,
        screen,
        Rect {
            x: 0,
            y: 0,
            w: sc,
            h: sr,
        },
        false,
    );
    let room = rows - 2;
    let used = (0..sr)
        .rev()
        .find(|y| !src.row_text(*y).trim().is_empty())
        .map_or(0, |y| y + 1);
    let top = used.saturating_sub(room);
    let w = sc.min(cols);
    for y in 0..room.min(sr - top) {
        for x in 0..w {
            let Some(cell) = src
                .cells
                .get(usize::from(top + y) * usize::from(sc) + usize::from(x))
            else {
                continue;
            };
            // A wide char cut by the pane's edge would spill past it.
            let cell = if cell.width == 1 && x + 1 >= w {
                FCell {
                    ch: ' ',
                    ..FCell::default()
                }
            } else {
                cell.clone()
            };
            f.put(x, y + 1, cell);
        }
    }
    let end = f.text(0, rows - 1, prompt, Style::default());
    (f, end)
}

/// Shows `run` until a run starts on the node, the pane is pointed elsewhere, or a typed line
/// starts an agent on `task`. Same answers as `compose`: `None` once input closed, else look again.
pub fn show(
    env: &Env,
    tty: &Tty,
    task: &str,
    run: &Past,
    pinned: bool,
    line: &mut String,
    nothing_live: &dyn Fn() -> bool,
) -> Option<bool> {
    let conn = match connect(env) {
        Ok(c) => c,
        Err(e) => {
            Tty::message(&format!("连不上 captaind：{}，重试中…", e.body.message));
            return tty.idle(POLL).then_some(false);
        }
    };
    // A headless run's keyframes are screens of raw JSON: its log, as text, says more.
    let offsets = if super::stream::is_stream(&conn, &run.id) {
        Vec::new()
    } else {
        keyframe_offsets(&conn, &run.id)
    };
    let mut at = offsets.len().checked_sub(1);
    let size = || terminal::size().unwrap_or((80, 24));
    let fetch = |at: Option<usize>| {
        let (c, r) = size();
        load(&conn, &run.id, &offsets, at, (c, r.saturating_sub(2))).unwrap_or_else(|e| {
            let mut s = Screen::new(c.max(1), 3, 0);
            let _ = s.write(format!("读不到回放：{}", e.body.message).as_bytes());
            s
        })
    };
    let mut screen = fetch(at);
    let mut prev: Option<Frame> = None;
    let mut note = String::new();
    loop {
        let (cols, rows) = size();
        let now_s = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let head = header(run, at.map(|i| (i, offsets.len())), now_s);
        let hint = if note.is_empty() {
            "现在没有 agent 在跑，打字 ⏎ 给它起一个 agent"
        } else {
            note.as_str()
        };
        let (frame, cx) = render(&screen, &head, &format!("{hint} > {line}"), cols, rows);
        let mut out = std::io::stdout();
        let _ = write!(
            out,
            "{}\x1b[{};{}H\x1b[?25h",
            diff(prev.as_ref(), &frame),
            rows,
            cx + 1
        );
        let _ = out.flush();
        prev = Some(frame);
        match tty.next(POLL) {
            None => {
                // A pane pinned to this run stays on it whatever ends later.
                let newer = !pinned
                    && last_ended(&conn, task)
                        .ok()
                        .flatten()
                        .is_some_and(|r| r.id != run.id);
                if newer || !nothing_live() {
                    return Some(true);
                }
            }
            Some(Input::Eof) => return None,
            Some(Input::Retarget) => {
                line.clear();
                return Some(true);
            }
            Some(Input::Resize) => {
                prev = None;
                if at.is_none() {
                    screen = fetch(at);
                }
            }
            Some(Input::Bytes(b)) => {
                if let Some(d) = step_key(&b) {
                    let moved = at.map(|i| {
                        i.saturating_add_signed(d)
                            .min(offsets.len().saturating_sub(1))
                    });
                    if moved != at {
                        at = moved;
                        screen = fetch(at);
                    }
                } else if let Typed::Line(text) = edit_line(line, &b) {
                    match super::start_agent(env, task, text.trim()) {
                        Ok(()) => return Some(true),
                        Err(e) => {
                            note = format!("起不了 agent：{}", e.body.message);
                            *line = text;
                        }
                    }
                }
            }
            Some(Input::Term(..)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_run_that_ended() {
        let list = json!({"items": [
            {"id": "r_3", "state": "queued", "model": "m", "endedAt": null},
            {"id": "r_2", "state": "killed", "model": "opus", "endedAt": "2026-12-19T06:00:00.000Z"},
            {"id": "r_1", "state": "exited", "model": "opus", "endedAt": "2026-12-18T06:00:00.000Z"},
        ]});
        let e = pick_ended(&list).unwrap();
        assert_eq!((e.id.as_str(), e.state.as_str()), ("r_2", "killed"));
        assert_eq!(pick_ended(&json!({"items": []})), None);
    }

    #[test]
    fn header_says_replay_which_run_and_where() {
        let run = Past {
            id: "r_1".into(),
            model: "opus".into(),
            state: "exited".into(),
            ended_at: "2026-12-19T06:00:00.000Z".into(),
        };
        let at = unix_seconds(&run.ended_at).unwrap();
        assert_eq!(
            header(&run, Some((2, 3)), at + 120),
            "回放（只读） · opus · exited · 结束于 2 分钟前 · 关键帧 3/3  ←/→ 翻看"
        );
        assert!(header(&run, None, at).ends_with("没有关键帧，只有日志末尾"));
    }

    #[test]
    fn arrows_step_other_keys_do_not() {
        assert_eq!(step_key(b"\x1b[D"), Some(-1));
        assert_eq!(step_key(b"\x1bOC"), Some(1));
        assert_eq!(step_key(b"\x1b[I"), None);
        assert_eq!(step_key(b"a"), None);
        assert_eq!(step_key(b"\x1b[D\x1b[D\x1b[D"), Some(-3));
        assert_eq!(step_key(b"\x1b[Dx"), None);
    }

    #[test]
    fn draws_header_bottom_of_screen_and_prompt() {
        let mut s = Screen::new(20, 10, 0);
        let _ = s.write(b"one\r\ntwo\r\nthree\r\nfour\r\nlast words");
        let (f, cx) = render(&s, "HEAD", "> hi", 20, 5);
        let rows: Vec<String> = (0..5)
            .map(|y| f.row_text(y).trim_end().to_owned())
            .collect();
        // Three rows of room: the run's bottom-most text, not its top.
        assert_eq!(rows, ["HEAD", "three", "four", "last words", "> hi"]);
        assert_eq!(cx, 4);
    }
}
