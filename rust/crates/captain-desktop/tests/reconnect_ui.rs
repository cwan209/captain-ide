//! The daemon restarts on every upgrade: what a page read, or could not read, while it was away is
//! read again once the app is connected again.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Data, Run};
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

type Reply = Result<Value, CaptainError>;

#[allow(clippy::unnecessary_wraps)] // the store's answer signature
fn down(_: &str, _: &Value) -> Reply {
    Err(CaptainError::new(
        ErrorCode::DaemonUnavailable,
        "captaind is not running (ENOENT at /x/captaind.sock)",
    ))
}

fn answer(app: &support::TestApp, cx: &mut TestAppContext, f: fn(&str, &Value) -> Reply) {
    cx.update(|cx| app.store.update(cx, |s, _| s.answer_with(f)));
}

/// The daemon goes away and comes back answering `f`.
fn restart(app: &support::TestApp, cx: &mut TestAppContext, f: fn(&str, &Value) -> Reply) {
    let mut data = cx.update(|cx| app.store.read(cx).data().clone());
    data.connected = false;
    app.set_data(cx, data.clone());
    answer(app, cx, f);
    data.connected = true;
    data.connects += 1;
    app.set_data(cx, data);
}

fn with_finished_run() -> Data {
    let mut data = support::sample();
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.current_run_id = Some("r_1".into());
    }
    data.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_b".into()),
            state: "exited".into(),
            exit_code: Some(0),
            ended_at: Some("2026-12-20T08:00:00Z".into()),
            ..Run::default()
        },
    );
    data
}

#[allow(clippy::unnecessary_wraps)] // the store's answer signature
fn recorded(method: &str, _: &Value) -> Reply {
    Ok(match method {
        "run.keyframes" => json!({"keyframes": [{"offset": 0, "cols": 80, "rows": 24}]}),
        "run.keyframe" => {
            json!({"keyframe": {"offset": 0, "cols": 80, "rows": 24, "data": "the last screen"}})
        }
        "run.log" => json!({"size": 0, "data": ""}),
        _ => json!({}),
    })
}

fn diag(app: &support::TestApp, cx: &mut TestAppContext) -> String {
    app.window(cx, |w, _| {
        w.find("term-diag").label().unwrap_or_default().to_owned()
    })
}

fn replay_reads(app: &support::TestApp, cx: &mut TestAppContext) -> usize {
    let calls = app.calls(cx);
    calls.iter().filter(|c| c.method == "run.keyframes").count()
}

/// Exploratory finding Y14: the terminal stayed blank until the app restarted.
#[gpui_kit::test]
fn a_finished_run_opened_offline_shows_once_connected(cx: &mut TestAppContext) {
    let app = support::open(cx, with_finished_run());
    answer(&app, cx, down);
    app.go(cx, Route::task("t_b"));
    assert!(diag(&app, cx).contains("snapshots 0"));
    restart(&app, cx, recorded);
    let shown = diag(&app, cx);
    assert!(shown.contains("snapshots 1 (last 15 B)"), "{shown}");
    assert!(shown.contains("status 已结束"), "{shown}");
    // On screen now: another restart has nothing to read again.
    let reads = replay_reads(&app, cx);
    restart(&app, cx, recorded);
    assert_eq!(replay_reads(&app, cx), reads);
}
