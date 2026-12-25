//! The PR strip of the task page: on every tab, what waits on the person first, and its buttons.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::Cell;
use std::rc::Rc;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_protocol::{CaptainError, ErrorCode};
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
    let failed = json!([{"taskId": "t_root", "askId": "a_gone", "step": "push",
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

fn methods(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    let calls = app.calls(cx).into_iter();
    calls
        .filter(|c| c.method.starts_with("source."))
        .map(|c| c.method)
        .collect()
}

#[gpui_kit::test]
fn an_unread_pr_is_looked_for_when_the_page_opens(cx: &mut TestAppContext) {
    let unread = json!({"items": [pr(7, "t_root", &Value::Null)], "failed": []});
    let app = open(cx, unread, 1280.);
    // No source reads the person's PRs here, so the desktop's own follows it. Once, not in a loop.
    let looked = ["source.list", "source.list", "source.add", "source.poll"];
    assert_eq!(methods(&app, cx), looked);
    app.window(cx, |w, cx| w.click("pr-refresh-0", cx));
    assert_eq!(methods(&app, cx), [looked, looked].concat());
}

#[gpui_kit::test]
fn a_look_reads_with_the_persons_own_source_and_says_what_stopped_it(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 1280.);
    let set = |signed_in: bool, cx: &mut TestAppContext| {
        let polled = Cell::new(false);
        cx.update(|cx| {
            app.store.update(cx, |s, _| {
                s.answer_with(move |method, _| match method {
                    "source.list" => Ok(json!({"items": [
                        {"name": "gh-mine", "kind": "github-pr", "enabled": true, "config": {}}]})),
                    "source.poll" if !signed_in => Err(CaptainError::new(
                        ErrorCode::Internal,
                        "gh api graphql failed (4): please run: gh auth login",
                    )),
                    "source.poll" => {
                        polled.set(true);
                        Ok(json!({}))
                    }
                    "task.prs" => {
                        let s = if polled.get() {
                            state("OPEN")
                        } else {
                            Value::Null
                        };
                        Ok(json!({"items": [pr(7, "t_root", &s)], "failed": []}))
                    }
                    _ => Ok(json!({"items": []})),
                });
            });
        });
    };
    set(false, cx);
    app.go(cx, Route::task("t_root"));
    let said = label(&app, cx, "pr-row-0").unwrap();
    assert!(
        said.starts_with("读不到") && said.contains("gh auth login"),
        "{said}"
    );
    set(true, cx);
    app.window(cx, |w, cx| w.click("pr-refresh-0", cx));
    let said = label(&app, cx, "pr-row-0").unwrap();
    assert!(said.starts_with("开着 · #7 PR 7"), "{said}");
    assert!(!methods(&app, cx).contains(&"source.add".to_owned()));
}

#[gpui_kit::test]
fn a_pr_that_could_not_be_read_is_read_again_on_a_press(cx: &mut TestAppContext) {
    let app = support::open_wide(cx, support::sample(), 1280.);
    let mut failed = pr(7, "t_root", &Value::Null);
    failed["sourceError"] = json!("gh: no network");
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    // Followed since the first look, by the desktop's own source alone.
                    "source.list" => json!({"items": [{"name": "desktop-prs", "kind": "github-pr",
                        "enabled": true, "config": {"mine": false, "prs": ["o/r#7"]}}]}),
                    "task.prs" => json!({"items": [failed], "failed": []}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    let before = methods(&app, cx).len();
    app.window(cx, |w, cx| w.click("pr-refresh-0", cx));
    assert_eq!(methods(&app, cx)[before..], ["source.list", "source.poll"]);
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

/// Beside a common title the box had room for "C…" of them, next to the button that merges.
#[gpui_kit::test]
fn on_the_result_page_what_stands_about_a_pr_has_its_own_line(cx: &mut TestAppContext) {
    let mut one = pr(7, "t_root", &state("OPEN"));
    one["title"] = json!("Let visitors book a lesson online and pay for it");
    let app = open(cx, json!({"items": [one], "failed": []}), 1280.);
    app.window(cx, |w, _| assert!(w.try_find("pr-facts-0").is_none()));
    app.window(cx, |w, cx| w.click("tab-result", cx));
    app.window(cx, |w, _| {
        let (facts, merge) = (w.find("pr-facts-0").bounds(), w.find("pr-merge-0").bounds());
        assert!(facts.top() >= merge.bottom());
        assert!(w.find("result-made").bounds().contains(&facts.center()));
    });
}
