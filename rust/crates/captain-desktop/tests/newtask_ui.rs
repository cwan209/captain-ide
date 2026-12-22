//! Headless tests of the new-task page (line N): typing, the checks, and the calls it makes.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const ID: &str = "t_0123456789abcdef0123456789abcdef";

fn answers(method: &str) -> Value {
    match method {
        "system.repos" => {
            json!({"workspace": "/w", "workspaceIsRepo": false, "repos": ["acme/api", "web"]})
        }
        "repo.create" => json!({"repo": "budget", "path": "/w/budget",
            "remote": {"state": "none", "url": null, "askId": null, "error": null}}),
        "task.create" | "task.get" => json!({"task": {"id": ID, "version": 2}}),
        _ => json!({}),
    }
}

fn open(cx: &mut TestAppContext) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, _| Ok(answers(m))));
    });
    app.go(cx, Route::NewTask);
    app
}

fn methods(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.calls(cx).into_iter().map(|c| c.method).collect()
}

#[gpui_kit::test]
fn a_plan_draft_in_a_new_repository_opens_its_page(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| {
        w.click("new-task-title", cx);
        w.input("记账脚本", cx);
        // Nothing picked in a workspace of repositories: the page says so, under the field.
        w.click("new-task-submit", cx);
    });
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("error-repo").label(),
            Some("选一个仓库，或新建，或不用仓库")
        );
    });
    assert_eq!(methods(&app, cx), ["system.repos"]);
    app.window(cx, |w, cx| {
        w.click("repo-new", cx);
    });
    app.window(cx, |w, cx| {
        w.click("new-repo-name", cx);
        w.input("budget", cx);
        w.click("new-task-submit", cx);
    });
    let calls = app.calls(cx);
    let tail: Vec<_> = calls
        .iter()
        .skip(1)
        .map(|c| (c.method.as_str(), &c.params))
        .collect();
    assert_eq!(tail[0], ("repo.create", &json!({"name": "budget"})));
    assert_eq!(
        tail[1],
        (
            "task.create",
            &json!({"title": "记账脚本", "phase": "draft", "repo": "budget"})
        )
    );
    assert_eq!(app.route(cx), Route::task(ID));
}

#[gpui_kit::test]
fn run_now_needs_brief_and_acceptance_then_approves(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| {
        w.click("new-task-title", cx);
        w.input("改 README", cx);
        w.click("mode-run", cx);
    });
    app.window(cx, |w, cx| {
        w.click("repo-acme/api", cx);
        w.click("model-sonnet", cx);
        w.click("new-task-submit", cx);
    });
    app.window(cx, |w, _| {
        assert!(
            w.find("error-brief")
                .label()
                .is_some_and(|l| l.contains("直接跑"))
        );
        assert!(w.try_find("error-acceptance").is_some());
    });
    app.window(cx, |w, cx| {
        w.click("new-task-brief", cx);
        w.input("加一段安装说明", cx);
        w.click("new-task-acceptance", cx);
        w.input("README 有安装段落", cx);
        w.click("new-task-submit", cx);
    });
    let calls = app.calls(cx);
    let create = calls
        .iter()
        .find(|c| c.method == "task.create")
        .expect("created");
    assert_eq!(create.params["repo"], "acme/api");
    assert_eq!(create.params["model"], "sonnet");
    assert_eq!(create.params["brief"], "加一段安装说明");
    let approve = calls
        .iter()
        .find(|c| c.method == "plan.approve")
        .expect("approved");
    assert_eq!(approve.params, json!({"id": ID, "expectVersion": 2}));
    assert_eq!(app.route(cx), Route::task(ID));
}

#[gpui_kit::test]
fn a_long_repository_list_is_searched(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let names: Vec<String> = (0..30).map(|n| format!("acme/api-{n:02}")).collect();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |_, _| {
                Ok(json!({"workspace": "/w", "workspaceIsRepo": false, "repos": names}))
            });
        });
    });
    app.go(cx, Route::NewTask);
    app.window(cx, |w, cx| {
        assert!(w.try_find("repo-acme/api-00").is_some());
        assert!(w.try_find("repo-acme/api-27").is_none());
        assert_eq!(
            w.find("repo-search-hint").label(),
            Some("还有 18 个没显示，用搜索框找")
        );
        w.click("repo-search", cx);
        w.input("api-27", cx);
    });
    app.window(cx, |w, cx| {
        assert!(w.try_find("repo-acme/api-00").is_none());
        assert!(w.try_find("repo-search-hint").is_none());
        w.click("repo-acme/api-27", cx);
    });
}
