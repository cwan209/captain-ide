//! An ended run in the task page's terminal. The daemon keeps no pty for it (attach answers
//! `not_found`), so the pane would stay black: instead it replays the run's last keyframe plus the
//! log written after it, read-only, and says the run ended. The same source the TUI's replay reads
//! (`captain-cli` `panel/follow/replay.rs`).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use captain_client::{CallOptions, ClientOptions, Connection, TermEvent};
use serde_json::{Value, json};

use crate::store::model::Run;

/// How much log is replayed at most: `run.log`'s cap, as in the TUI.
const LOG_TAIL: u64 = 1024 * 1024;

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
) -> Vec<TermEvent> {
    let mut out = Vec::new();
    let headless = keyframe.is_none() && looks_like_stream(&log);
    if let Some((data, cols, rows)) = keyframe {
        out.push(TermEvent::Snapshot { data, cols, rows });
    }
    if headless {
        out.push(TermEvent::Output(
            "这是无头运行，没有终端画面：过程见「报告」页。\r\n"
                .as_bytes()
                .to_vec(),
        ));
    } else if !log.is_empty() {
        out.push(TermEvent::Output(log));
    }
    out.push(TermEvent::Output(end_line(state)));
    out.push(end_event(state, exit_code));
    out
}

fn end_event(state: &str, exit_code: Option<i64>) -> TermEvent {
    TermEvent::Ended {
        state: state.to_owned(),
        exit_code,
    }
}

/// Plain attributes, a fresh line, the end mark dimmed (the pane paints its own palette).
#[must_use]
pub fn end_line(state: &str) -> Vec<u8> {
    let how = match state {
        "killed" => "运行已被停止",
        "interrupted" => "运行被中断",
        _ => "运行已结束",
    };
    format!(
        "\x1b[0m\r\n\x1b[2m── {how} · 只读回放 · 右键任务 → 启动运行，或 换模型重跑… ──\x1b[0m\r\n"
    )
    .into_bytes()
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
) -> Result<Vec<TermEvent>, String> {
    let conn = Connection::connect(opts).map_err(|e| e.body.message)?;
    let call = |method: &str, params: Value| {
        conn.call(method, &params, &CallOptions::default())
            .map_err(|e| e.body.message)
    };
    let last = call("run.keyframes", json!({"id": run}))?["keyframes"]
        .as_array()
        .and_then(|k| k.iter().filter_map(|k| k["offset"].as_u64()).max());
    let keyframe = match last {
        Some(at) => keyframe(&call("run.keyframe", json!({"id": run, "at": at}))?),
        None => None,
    };
    let from = keyframe.as_ref().map_or(0, |(at, _)| *at);
    let size = call("run.log", json!({"id": run, "offset": 0, "limit": 1}))?["size"]
        .as_u64()
        .unwrap_or(0);
    let from = from.max(size.saturating_sub(LOG_TAIL));
    let log = if from < size {
        let r = call(
            "run.log",
            json!({"id": run, "offset": from, "limit": LOG_TAIL}),
        )?;
        STANDARD
            .decode(r["data"].as_str().unwrap_or_default())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(events(keyframe.map(|(_, k)| k), log, state, exit_code))
}

/// `run.keyframe`'s answer as (its log offset, (screen bytes, cols, rows)).
fn keyframe(r: &Value) -> Option<(u64, Screen)> {
    let k = &r["keyframe"];
    let dim = |f: &str| {
        k[f].as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .filter(|v| *v > 0)
    };
    let data = k["data"].as_str()?.as_bytes().to_vec();
    Some((k["offset"].as_u64()?, (data, dim("cols")?, dim("rows")?)))
}

/// The pane's source for an ended run: a fed source whose events a thread loads and sends.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub fn connect(
    opts: Result<ClientOptions, String>,
    run: String,
    state: String,
    exit_code: Option<i64>,
) -> crate::term::pane::Connect {
    Box::new(move |_, _| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("run-replay".into())
            .spawn(move || {
                let evs = opts
                    .and_then(|o| load(&o, &run, &state, exit_code))
                    .unwrap_or_else(|e| {
                        let msg = format!("读不到这次运行的输出：{e}");
                        vec![
                            TermEvent::Output(msg.into_bytes()),
                            TermEvent::Output(end_line(&state)),
                            end_event(&state, exit_code),
                        ]
                    });
                for ev in evs {
                    if tx.send(ev).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok((crate::term::source::Source::Fed, rx))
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
        assert!(all.contains("运行已结束 · 只读回放"));
        assert!(matches!(
            evs.last(),
            Some(TermEvent::Ended {
                exit_code: Some(0),
                ..
            })
        ));
    }

    #[test]
    fn nothing_recorded_still_says_it_ended() {
        let all = bytes(&events(None, Vec::new(), "killed", None));
        assert!(all.contains("运行已被停止") && all.contains("启动运行"));
    }

    #[test]
    fn headless_log_points_to_the_report() {
        let log = b"{\"type\":\"system\"}\n{\"type\":\"result\"}\n".to_vec();
        let all = bytes(&events(None, log, "exited", Some(0)));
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
