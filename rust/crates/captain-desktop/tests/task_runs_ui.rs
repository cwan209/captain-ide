//! Headless test of a task whose run is older than the newest runs the store reads (12/22: its page
//! said "还没有运行").
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::store::live::RUNS_PAGE;
use captain_desktop::store::model::{Data, Run};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

fn crowded() -> Data {
    let mut data = support::sample();
    if let Some(n) = data.nodes.iter_mut().find(|n| n.id == "t_b") {
        n.current_run_id = Some("r_old".into());
    }
    for i in 0..RUNS_PAGE {
        let id = format!("r_{i}");
        let run = Run {
            id: id.clone(),
            task_id: Some("t_a".into()),
            state: "exited".into(),
            ended_at: Some("2026-12-22T08:00:00Z".into()),
            ..Run::default()
        };
        data.runs.insert(id, run);
    }
    data
}

#[gpui_kit::test]
fn a_task_shows_its_run_from_before_the_newest_ones(cx: &mut TestAppContext) {
    let app = support::open(cx, crowded());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|method, params| {
                Ok(if method == "run.list" && params["taskId"] == "t_b" {
                    json!({"items": [{
                        "id": "r_old", "taskId": "t_b", "state": "exited", "role": "worker",
                        "endedAt": "2026-12-20T08:00:00Z",
                    }], "nextCursor": null})
                } else {
                    json!({})
                })
            });
        });
    });
    let reads = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        calls.iter().filter(|c| c.method == "run.list").count()
    };
    let has_terminal =
        |cx: &mut TestAppContext| app.window(cx, |w, _| w.try_find("term-pane").is_some());
    app.go(cx, Route::task("t_b"));
    assert!(has_terminal(cx));
    assert_eq!(reads(cx), 1);
    // The next copy of the newest runs still lacks it: kept, without another read.
    app.set_data(cx, crowded());
    assert!(has_terminal(cx));
    assert_eq!(reads(cx), 1);
    // A run changed: read again.
    let mut data = crowded();
    data.bumps.insert("run".into(), 1);
    app.set_data(cx, data);
    assert!(has_terminal(cx));
    assert_eq!(reads(cx), 2);
}
