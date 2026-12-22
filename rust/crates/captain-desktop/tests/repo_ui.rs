//! Headless test of 换仓库… on the task page: the repository Captain picked shows and changes.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::store::model::{Data, Run};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn data() -> Data {
    let mut d = Data {
        nodes: vec![support::node("t_root", None, "导出 CSV", "todo")],
        ..Data::default()
    };
    d.nodes[0].repo = Some("web".into());
    d.nodes[0].version = 4;
    d
}

/// Opens the task's page, picks `acme/api`, and gives back what that sent under `method`.
fn pick_api(cx: &mut TestAppContext, d: Data, method: &str) -> (support::TestApp, Vec<Value>) {
    let app = support::open(cx, d);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|m, _| {
                Ok(match m {
                    "system.repos" => {
                        json!({"workspaceIsRepo": false, "repos": ["acme/api", "web"]})
                    }
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |w, cx| {
        assert_eq!(w.find("detail-repo").label(), Some("仓库 web ▾"));
        w.click("detail-repo", cx);
    });
    app.window(cx, |w, cx| w.click("repo-acme/api", cx));
    app.window(cx, |_, _| {});
    let sent = app
        .calls(cx)
        .into_iter()
        .filter(|c| c.method == method)
        .map(|c| c.params)
        .collect();
    (app, sent)
}

#[gpui_kit::test]
fn before_any_run_it_changes_the_task(cx: &mut TestAppContext) {
    let (_, sent) = pick_api(cx, data(), "task.update");
    assert_eq!(
        sent,
        [json!({"id": "t_root", "expectVersion": 4, "patch": {"repo": "acme/api"}})]
    );
}

#[gpui_kit::test]
fn once_started_captain_is_told(cx: &mut TestAppContext) {
    let mut d = data();
    d.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_root".into()),
            state: "exited".into(),
            role: "leader".into(),
            ended_at: Some("2026-12-22T00:00:00Z".into()),
            ..Run::default()
        },
    );
    let (app, sent) = pick_api(cx, d, "captain.send");
    assert_eq!(sent.len(), 1, "{sent:?}");
    let text = sent[0]["text"].as_str().unwrap();
    assert!(text.contains("captain://task/t_root") && text.contains("acme/api"));
    assert_eq!(app.route(cx), Route::Home);
    // The old tree is held first, so it cannot land meanwhile.
    let calls = app.calls(cx);
    let at = |m: &str| calls.iter().position(|c| c.method == m).unwrap();
    assert!(at("task.update") < at("captain.send"));
    assert_eq!(
        calls[at("task.update")].params["patch"],
        json!({"intent": "blocked"})
    );
}
