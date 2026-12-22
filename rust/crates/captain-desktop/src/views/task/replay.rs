//! An ended run in the task page's terminal. The daemon keeps no pty for it (attach answers
//! `not_found`), so the pane would stay black: instead it replays the run's last keyframe plus the
//! log written after it, read-only, and says the run ended. The same source the TUI's replay reads
//! (`captain-cli` `panel/follow/replay.rs`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::{CallOptions, ClientOptions, Connection, TermEvent};
use serde_json::{Value, json};

use crate::store::model::Run;
use crate::{t, tf};

/// How much log is replayed at most: `run.log`'s cap, as in the TUI.
const LOG_TAIL: u64 = 1024 * 1024;

/// Leaving the alternate screen, which Claude's conversation is drawn on. At exit it does this and
/// prints `claude --resume …` on the main screen, so a replay to the very end showed only that line
/// (Mac mini, 12/22).
const LEAVE_ALT: &[u8] = b"\x1b[?1049l";

/// What the daemon writes in a run's log where it begins to stop it, and where a later process of
/// the same run goes on (`captain-daemon` `supervisor/mod.rs`, keep them in step): after the first
/// come only `/exit` and Claude's own exit dialog.
const STOP_MARK: &[u8] = b"\x1b]7502;captain-stop\x07";
const START_MARK: &[u8] = b"\x1b]7502;captain-start\x07";

/// What a program still writes after leaving for good: more than this and it went on working.
const LAST_WORDS: usize = 4096;

/// A keyframe's screen bytes and the size they were drawn at.
pub type Screen = (Vec<u8>, u16, u16);

/// A run whose process is gone: the protocol's terminal states (transitions.ts), or an end time.
#[must_use]
pub fn ended(r: &Run) -> bool {
    r.ended_at.is_some() || matches!(r.state.as_str(), "exited" | "killed" | "interrupted")
}

/// What the pane is fed: the last keyframe as a snapshot, the log after it, the end line, then the
/// end itself, which the pane's status line shows with the exit code.
/// With no keyframe the log's tail is replayed as it is; a headless run's stream-json log is not a
/// screen, so it gets a pointer to the report instead.
#[must_use]
pub fn events(
    keyframe: Option<Screen>,
    log: Vec<u8>,
    state: &str,
    exit_code: Option<i64>,
    boxed: bool,
) -> Vec<TermEvent> {
    let mut out = Vec::new();
    let headless = keyframe.is_none() && looks_like_stream(&log);
    if let Some((data, cols, rows)) = keyframe {
        out.push(TermEvent::Snapshot { data, cols, rows });
    }
    if headless {
        out.push(TermEvent::Output(
            t!("这是无头运行，没有终端画面：过程见「报告」页。\r\n", "This was a headless run with no terminal screen: see the Report page for what happened.\r\n")
                .as_bytes()
                .to_vec(),
        ));
    } else if !log.is_empty() {
        out.push(TermEvent::Output(log));
    }
    out.push(TermEvent::Output(end_line(state, boxed)));
    out.push(end_event(state, exit_code));
    out
}

fn end_event(state: &str, exit_code: Option<i64>) -> TermEvent {
    TermEvent::Ended {
        state: state.to_owned(),
        exit_code,
    }
}

/// How much of the log's tail to replay: up to where the daemon began to stop it, or where the
/// program left its full screen at exit, else all of it.
#[must_use]
pub fn conversation_end(log: &[u8]) -> usize {
    let last = |mark: &[u8]| log.windows(mark.len()).rposition(|w| w == mark);
    if let Some(at) = last(STOP_MARK).filter(|at| last(START_MARK).is_none_or(|s| s < *at)) {
        return at;
    }
    log.windows(LEAVE_ALT.len())
        .rposition(|w| w == LEAVE_ALT)
        .filter(|at| log.len() - at <= LAST_WORDS)
        .unwrap_or(log.len())
}

/// Plain attributes, a fresh line at the bottom, the end mark in reverse video: a program stopped
/// at a question still shows it above, and a dim line lost to that (Mac mini 12/22). A message box under the terminal says itself how to go on; without one the line does.
#[must_use]
pub fn end_line(state: &str, boxed: bool) -> Vec<u8> {
    let how = match state {
        "killed" => t!("运行已被停止", "The run was stopped"),
        "interrupted" => t!("运行被中断", "The run was interrupted"),
        _ => t!("运行已结束", "The run ended"),
    };
    let next = if boxed {
        ""
    } else {
        t!(
            " · 右键任务 → 启动运行，或 换模型重跑…",
            " · right-click the task → Start run, or Rerun with another model…"
        )
    };
    let replay = t!("只读回放", "read-only replay");
    format!("\x1b[0m\x1b[999;1H\r\n\x1b[7m── {how} · {replay}{next} ──\x1b[0m\r\n").into_bytes()
}

fn looks_like_stream(log: &[u8]) -> bool {
    let start = log.iter().position(|b| !b.is_ascii_whitespace());
    let Some(rest) = start.and_then(|i| log.get(i..)) else {
        return false;
    };
    let line = rest.split(|b| *b == b'\n').next().unwrap_or_default();
    rest.first() == Some(&b'{')
        && serde_json::from_slice::<Value>(line).map_or_else(
            |_| line.starts_with(b"{\"type\":"),
            |v| v.get("type").is_some(),
        )
}

/// Reads the run's last keyframe and the log after it (blocking: call it off the UI thread).
pub fn load(
    opts: &ClientOptions,
    run: &str,
    state: &str,
    exit_code: Option<i64>,
    boxed: bool,
) -> Result<Vec<TermEvent>, String> {
    let conn = Connection::connect(opts).map_err(|e| e.body.message)?;
    let call = |method: &str, params: Value| {
        conn.call(method, &params, &CallOptions::default())
            .map_err(|e| e.body.message)
    };
    let frames = call("run.keyframes", json!({"id": run}))?["keyframes"].take();
    let size = call("run.log", json!({"id": run, "offset": 0, "limit": 1}))?["size"]
        .as_u64()
        .unwrap_or(0);
    let tail = size.saturating_sub(LOG_TAIL);
    let r = call(
        "run.log",
        json!({"id": run, "offset": tail, "limit": LOG_TAIL}),
    )?;
    let mut log = STANDARD
        .decode(r["data"].as_str().unwrap_or_default())
        .unwrap_or_default();
    log.truncate(conversation_end(&log));
    let end = tail + log.len() as u64;
    // The daemon takes the last keyframe after the exit, past the conversation's end.
    let at = |k: &Value| k["offset"].as_u64();
    let frames = frames.as_array().cloned().unwrap_or_default();
    let last = frames.iter().filter_map(at).filter(|o| *o <= end).max();
    let keyframe = match last {
        Some(at) => keyframe(&call("run.keyframe", json!({"id": run, "at": at}))?),
        // None early enough: the log alone, at the size it was drawn at.
        None => frames
            .iter()
            .max_by_key(|k| at(k))
            .and_then(|k| Some((tail, (Vec::new(), dim(k, "cols")?, dim(k, "rows")?)))),
    };
    let from = keyframe.as_ref().map_or(tail, |(at, _)| (*at).max(tail)) - tail;
    log.drain(..usize::try_from(from).unwrap_or(0).min(log.len()));
    Ok(events(
        keyframe.map(|(_, k)| k),
        log,
        state,
        exit_code,
        boxed,
    ))
}

fn dim(k: &Value, f: &str) -> Option<u16> {
    k[f].as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .filter(|v| *v > 0)
}

/// `run.keyframe`'s answer as (its log offset, (screen bytes, cols, rows)).
fn keyframe(r: &Value) -> Option<(u64, Screen)> {
    let k = &r["keyframe"];
    let data = k["data"].as_str()?.as_bytes().to_vec();
    Some((
        k["offset"].as_u64()?,
        (data, dim(k, "cols")?, dim(k, "rows")?),
    ))
}

/// The replay's events, or a line saying why there is none (blocking: run it off the UI thread).
#[must_use]
pub fn load_or_say(
    opts: Result<ClientOptions, String>,
    run: &str,
    state: &str,
    exit_code: Option<i64>,
    boxed: bool,
) -> Vec<TermEvent> {
    opts.and_then(|o| load(&o, run, state, exit_code, boxed))
        .unwrap_or_else(|e| {
            vec![
                TermEvent::Output(
                    tf!(
                        "读不到这次运行的输出：{e}",
                        "Can't read this run's output: {e}"
                    )
                    .into_bytes(),
                ),
                TermEvent::Output(end_line(state, boxed)),
                end_event(state, exit_code),
            ]
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(evs: &[TermEvent]) -> String {
        evs.iter()
            .map(|e| match e {
                TermEvent::Snapshot { data, .. } | TermEvent::Output(data) => {
                    String::from_utf8_lossy(data).into_owned()
                }
                _ => String::new(),
            })
            .collect()
    }

    #[test]
    fn keyframe_then_log_then_end_line() {
        let evs = events(
            Some((b"screen".to_vec(), 80, 24)),
            b"more".to_vec(),
            "exited",
            Some(0),
            true,
        );
        assert!(matches!(
            evs[0],
            TermEvent::Snapshot {
                cols: 80,
                rows: 24,
                ..
            }
        ));
        let all = bytes(&evs);
        assert!(all.starts_with("screenmore"));
        assert!(all.contains("运行已结束 · 只读回放 ──"));
        assert!(matches!(
            evs.last(),
            Some(TermEvent::Ended {
                exit_code: Some(0),
                ..
            })
        ));
    }

    #[test]
    fn the_replay_stops_where_claude_left_its_screen() {
        let log = b"answer\x1b[?1049l\x1b[0m\r\nResume this session with:\r\nclaude --resume x\r\n";
        assert_eq!(&log[..conversation_end(log)], b"answer");
        assert_eq!(conversation_end(b"plain output"), 12);
        // A program that left a full screen (a pager) and went on: all of it.
        let mut went_on = b"less\x1b[?1049l".to_vec();
        went_on.resize(LAST_WORDS * 2, b'x');
        assert_eq!(conversation_end(&went_on), went_on.len());
    }

    #[test]
    fn the_replay_stops_where_the_daemon_began_to_stop_it() {
        let log = |parts: &[&[u8]]| parts.concat();
        let bye: &[u8] = b"/exit Background work is running";
        assert_eq!(conversation_end(&log(&[b"hi", STOP_MARK, bye])), 2);
        // Resumed after that: the conversation goes on.
        let resumed = log(&[b"hi", STOP_MARK, bye, START_MARK, b"more"]);
        assert_eq!(conversation_end(&resumed), resumed.len());
        let src = include_str!("../../../../captain-daemon/src/supervisor/mod.rs");
        for mark in [STOP_MARK, START_MARK] {
            let word = String::from_utf8_lossy(&mark[2..mark.len() - 1]).into_owned();
            assert!(src.contains(&format!("\\x1b]{word}\\x07")), "{word}");
        }
    }

    #[test]
    fn nothing_recorded_still_says_it_ended() {
        let all = bytes(&events(None, Vec::new(), "killed", None, false));
        assert!(all.contains("运行已被停止") && all.contains("启动运行"));
    }

    #[test]
    fn headless_log_points_to_the_report() {
        let log = b"{\"type\":\"system\"}\n{\"type\":\"result\"}\n".to_vec();
        let all = bytes(&events(None, log, "exited", Some(0), false));
        assert!(all.contains("报告") && !all.contains("\"type\""));
    }

    #[test]
    fn keyframe_answer_parses() {
        let r =
            json!({"keyframe": {"offset": 9, "cols": 80, "rows": 24, "data": "x", "takenAt": ""}});
        assert_eq!(keyframe(&r), Some((9, (b"x".to_vec(), 80, 24))));
        assert_eq!(keyframe(&json!({"keyframe": null})), None);
    }

    #[test]
    fn ended_states() {
        let run = |state: &str| Run {
            state: state.into(),
            ..Run::default()
        };
        assert!(!ended(&run("running")));
        assert!(ended(&run("exited")));
    }
}
