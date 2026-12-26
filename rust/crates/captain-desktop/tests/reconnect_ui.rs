//! The daemon restarts on every upgrade: what a page read, or could not read, while it was away is
//! read again once the app is connected again.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Data, Run};
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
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

/// The terminal went empty for a moment when a run ended under the person's eyes (Mac mini 12/23).
#[gpui_kit::test]
fn a_run_that_ends_stays_on_screen_until_its_replay_is_read(cx: &mut TestAppContext) {
    let ended = with_finished_run();
    let mut live = ended.clone();
    let run = live.runs.get_mut("r_1").unwrap();
    (run.state, run.ended_at, run.exit_code) = ("running".into(), None, None);
    let app = support::open(cx, live);
    answer(&app, cx, recorded);
    app.go(cx, Route::task("t_b"));
    let before = diag(&app, cx);
    assert!(before.contains("status no daemon"), "{before}");
    // Drawn before the replay's reads had a turn.
    cx.update(|cx| app.store.update(cx, |s, cx| s.set_data(ended, cx)));
    assert_eq!(diag(&app, cx), before);
    let after = diag(&app, cx);
    assert!(after.contains("snapshots 1 (last 15 B)"), "{after}");
}

/// Every page opened while the daemon is away makes its reads again once it is back. What a page
/// asks is taken from its first try, so a read added later is covered too.
#[gpui_kit::test]
fn every_page_opened_offline_reads_again(cx: &mut TestAppContext) {
    let app = support::open(cx, with_finished_run());
    answer(&app, cx, down);
    let tab = |tab| Route::Task {
        id: "t_b".into(),
        tab,
    };
    let wiki = Route::Wiki {
        slug: Some("w_1".into()),
    };
    for (route, reads) in [
        (tab(TaskTab::Work), &["artifact.list", "task.history"][..]),
        (tab(TaskTab::Plan), &["plan.get", "comment.list"]),
        (tab(TaskTab::Report), &["task.report"]),
        (tab(TaskTab::Trial), &["trial.list", "trial.presets"]),
        (tab(TaskTab::Code), &["code.diff"]),
        (wiki, &["wiki.list", "wiki.show"]),
        (Route::Artifacts, &["artifact.list"]),
        (Route::Lessons, &["lesson.list"]),
        (Route::Connectors, &["connector.list"]),
        (Route::Archive, &["task.tree"]),
    ] {
        app.go(cx, route.clone());
        app.window(cx, |_, _| ());
        let first = app.calls(cx).len();
        for read in reads {
            let asked = app.calls(cx).iter().any(|c| c.method == *read);
            assert!(asked, "{route:?} asks {read}");
        }
        restart(&app, cx, down);
        // The report and the code list wait a moment between two reads.
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        for read in reads {
            let again = app.calls(cx)[first..].iter().any(|c| c.method == *read);
            assert!(again, "{route:?} asks {read} again");
        }
    }
}

#[gpui_kit::test]
fn an_error_from_offline_goes_once_connected(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    answer(&app, cx, down);
    app.go(cx, Route::Archive);
    app.window(cx, |w, _| assert!(w.try_find("archive-notice").is_some()));
    restart(&app, cx, |_, _| Ok(json!({"nodes": [], "deps": []})));
    app.window(cx, |w, _| assert!(w.try_find("archive-notice").is_none()));
    answer(&app, cx, down);
    app.go(cx, Route::Connectors);
    let shown = "读连接器失败：没连上 Quoll 后台，连上后再试";
    app.window(cx, |w, _| assert!(w.try_find_by_label(shown).is_some()));
    restart(&app, cx, |_, _| Ok(json!({"items": []})));
    app.window(cx, |w, _| assert!(w.try_find_by_label(shown).is_none()));
}

/// Y17: "not connected" stayed on the page until it was closed by hand.
#[gpui_kit::test]
fn a_send_refused_offline_stops_saying_so_once_connected(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    answer(&app, cx, down);
    app.window(cx, |w, cx| {
        w.click("captain-input", cx);
        w.input("你好", cx);
        w.press("enter", cx);
    });
    app.window(cx, |w, _| {
        let said = w.find("captain-notice").label().map(str::to_owned);
        assert!(said.unwrap().contains("没连上 Quoll 后台"));
    });
    restart(&app, cx, |_, _| Ok(json!({})));
    app.window(cx, |w, _| assert!(w.try_find("captain-notice").is_none()));
}

/// A daemon that stood still for 20 s looked as if nothing had happened (exploration, 12/23).
#[gpui_kit::test]
fn a_daemon_that_does_not_answer_is_said_in_the_title_bar(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let said = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            w.try_find("connection")
                .map(|e| e.label().unwrap_or_default().to_owned())
        })
    };
    assert_eq!(said(cx), None);
    cx.update(|cx| app.store.update(cx, |s, cx| s.set_silent(true, cx)));
    assert_eq!(said(cx).as_deref(), Some("Quoll 后台没有回应"));
    cx.update(|cx| app.store.update(cx, |s, cx| s.set_silent(false, cx)));
    assert_eq!(said(cx), None);
}

#[allow(clippy::unnecessary_wraps)] // the store's answer signature
fn with_agents(method: &str, _: &Value) -> Reply {
    Ok(match method {
        "agents.list" => json!({
            "programs": [{"program": "claude", "state": "signed_in"}],
            "roles": [{"role": "worker", "chosen": null, "model": "opus", "program": "claude", "able": ["claude"]}],
        }),
        _ => json!({}),
    })
}

/// The settings went on saying "not connected" where the AI of each role is chosen.
#[gpui_kit::test]
fn the_ai_of_each_role_shows_once_connected(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    answer(&app, cx, down);
    app.go(cx, Route::Settings);
    assert!(app.window(cx, |w, _| w.try_find("agent-worker-now").is_none()));
    restart(&app, cx, with_agents);
    assert!(app.window(cx, |w, _| w.try_find("agent-worker-now").is_some()));
}
