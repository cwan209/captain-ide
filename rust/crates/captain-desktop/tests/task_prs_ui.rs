//! The PR strip of the task page: on every tab, what waits on the person first, and its buttons.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn pr(n: u32, task: &str, status: &Value) -> Value {
    json!({"taskId": task, "url": format!("https://github.com/o/r/pull/{n}"),
        "key": format!("o/r#{n}"), "title": format!("PR {n}"), "status": status,
        "polledAt": null, "sourceState": null, "sourceError": null,
        "doing": {"state": "none", "about": null, "runId": null, "askId": null}})
}

fn state(state: &str) -> Value {
    json!({"state": state, "draft": false, "checks": "SUCCESS", "review": null,
        "mergeable": "MERGEABLE", "headSha": "a"})
}

/// The app on the task's page, with `prs` as what `task.prs` answers.
fn open(cx: &mut TestAppContext, prs: Value, width: f32) -> support::TestApp {
    let app = support::open_wide(cx, support::sample(), width);
    answer(&app, cx, prs);
    app.go(cx, Route::task("t_root"));
    app
}

fn answer(app: &support::TestApp, cx: &mut TestAppContext, prs: Value) {
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "task.prs" => prs.clone(),
                    _ => json!({"items": []}),
                })
            });
        });
    });
}

fn label(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    app.window(cx, |w, _| {
        w.try_find(id).and_then(|e| e.label().map(str::to_owned))
    })
}

#[gpui_kit::test]
fn every_tab_shows_the_prs_and_the_rest_unfolds(cx: &mut TestAppContext) {
    let items: Vec<Value> = (1..=5)
        .map(|n| pr(n, "t_root", &state(if n > 3 { "MERGED" } else { "OPEN" })))
        .collect();
    let app = open(cx, json!({"items": items, "failed": []}), 1280.);
    for tab in ["tab-work", "tab-plan", "tab-code"] {
        app.window(cx, |w, cx| w.click(tab, cx));
        assert_eq!(
            label(&app, cx, "pr-row-0").as_deref(),
            Some("开着 · #1 PR 1 · o/r · CI 过了 · 没有冲突"),
            "{tab}"
        );
    }
    app.window(cx, |w, cx| {
        assert!(w.try_find("pr-row-3").is_none());
        w.click("pr-more", cx);
    });
    app.window(cx, |w, _| assert!(w.try_find("pr-row-4").is_some()));
}

#[gpui_kit::test]
fn a_task_without_prs_has_no_strip_until_one_comes(cx: &mut TestAppContext) {
    let app = open(cx, json!({"items": [], "failed": []}), 1280.);
    app.window(cx, |w, _| assert!(w.try_find("pr-strip").is_none()));
    answer(
        &app,
        cx,
        json!({"items": [pr(7, "t_root", &state("OPEN"))], "failed": []}),
    );
    let mut data = support::sample();
    data.bumps.insert("source".into(), 1);
    app.set_data(cx, data);
    app.window(cx, |w, _| assert!(w.try_find("pr-row-0").is_some()));
}

#[gpui_kit::test]
fn a_failed_push_goes_to_its_task_and_a_pr_to_the_browser(cx: &mut TestAppContext) {
    let failed = json!([{"taskId": "t_root", "askId": "a_1", "step": "push",
        "branch": "captain/t_root", "reason": "remote: denied"}]);
    let app = open(
        cx,
        json!({"items": [pr(7, "t_root", &state("OPEN"))], "failed": failed}),
        1280.,
    );
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    app.window(cx, |w, cx| w.click("pr-handle-0", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_root".into(),
            tab: TaskTab::Work
        }
    );
    app.window(cx, |w, cx| w.click("pr-open-1", cx));
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/o/r/pull/7")
    );
}

#[gpui_kit::test]
fn refreshing_an_unread_pr_starts_following_it(cx: &mut TestAppContext) {
    let app = open(
        cx,
        json!({"items": [pr(7, "t_root", &Value::Null)], "failed": []}),
        1280.,
    );
    // Loading the page only reads; the click follows the PR and polls it.
    assert!(!app.calls(cx).iter().any(|c| c.method == "source.add"));
    app.window(cx, |w, cx| w.click("pr-refresh-0", cx));
    let calls: Vec<_> = app.calls(cx).into_iter().map(|c| c.method).collect();
    let at = |m: &str| calls.iter().position(|c| c == m);
    assert!(at("source.add").is_some(), "calls: {calls:?}");
    assert!(at("source.add") < at("source.poll"), "calls: {calls:?}");
    assert!(calls.iter().rposition(|c| c == "task.prs") > at("source.poll"));
}

#[gpui_kit::test]
fn a_narrow_window_keeps_the_button_in_sight(cx: &mut TestAppContext) {
    let mut one = pr(7, "t_root", &state("OPEN"));
    one["title"] = json!("一个很长很长的标题".repeat(12));
    one["doing"] = json!({"state": "working", "about": "ci", "runId": null, "askId": null});
    let app = open(cx, json!({"items": [one], "failed": []}), 800.);
    let clicked = Rc::new(Cell::new(false));
    app.window(cx, |w, cx| {
        let right = w.find("pr-open-0").bounds().right();
        clicked.set(right <= w.viewport_size().width);
        w.click("pr-open-0", cx);
    });
    assert!(clicked.get() && cx.opened_url().is_some());
}
