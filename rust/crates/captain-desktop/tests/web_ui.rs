//! Headless tests of a web page an agent made, shown in the app (Luke 12/25). There is no web view
//! here, so the page itself says that it can't show and offers the browser.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::views::home::beside;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

#[gpui_kit::test]
fn a_page_that_cannot_show_here_opens_in_the_browser(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open(cx, support::sample());
    let path = file.to_str().unwrap().to_owned();
    app.go(cx, Route::Reader { path, line: None });
    app.window(cx, |w, _| {
        assert_eq!(w.find("web-name").label(), Some("report.html"));
        let said = w.find("web-failed").label().unwrap().to_owned();
        assert!(said.starts_with("这里显示不了"), "{said}");
    });
    app.window(cx, |w, cx| w.click("web-browser", cx));
    assert_eq!(cx.opened_path(), Some(file));
}

#[gpui_kit::test]
fn at_a_line_its_source_shows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open(cx, support::sample());
    let path = file.to_str().unwrap().to_owned();
    app.go(
        cx,
        Route::Reader {
            path,
            line: Some(1),
        },
    );
    app.window(cx, |w, _| {
        assert!(w.try_find("web-view").is_none());
        assert!(w.try_find("reader-name").is_some());
    });
}

#[gpui_kit::test]
fn on_home_it_stands_beside_the_chat(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open_wide(cx, support::sample(), 1280.);
    app.go(cx, Route::Home);
    assert!(cx.update(|cx| beside::show_web(file, cx)));
    cx.run_until_parked();
    app.window(cx, |_, _| ());
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        assert_eq!(w.find("beside-name").label(), Some("report.html"));
        let (chat, page) = (
            w.find("captain-input").bounds(),
            w.find("web-view").bounds(),
        );
        assert!(chat.right() <= page.left(), "{chat:?} {page:?}");
    });
    app.window(cx, |w, cx| w.click("beside-close", cx));
    app.window(cx, |w, _| assert!(w.try_find("web-view").is_none()));
}

#[gpui_kit::test]
fn a_task_shows_the_page_it_made_above_its_words(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("report.html"), "<h1>Disk").unwrap();
    let mut data = support::sample();
    for n in &mut data.nodes {
        n.no_repo = true;
        n.display_state = "done".into();
    }
    let app = support::open(cx, data);
    let path = dir.path().to_str().unwrap().to_owned();
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| {
                Ok(match method {
                    "code.tree" => json!({"files": ["report.html"], "truncated": false}),
                    "code.dir" => {
                        json!({"path": path, "kind": "plain", "taskId": "t_root", "note": null})
                    }
                    "task.result" => json!({"reply": {"taskId": "t_root", "runId": "r_1",
                        "role": "worker", "model": "opus", "text": "The disk is full.",
                        "at": "2026-12-22T00:00:00Z"}, "subtasks": []}),
                    _ => json!({"items": []}),
                })
            });
        });
    });
    let at = Route::Task {
        id: "t_root".into(),
        tab: TaskTab::Result,
    };
    app.go(cx, at);
    app.window(cx, |w, _| {
        let page = w.find("result-web");
        assert_eq!(page.label(), Some("report.html"));
        let words = w.find("result-answer").bounds();
        assert!(w.find("result-head").bounds().bottom() <= page.bounds().top());
        assert!(page.bounds().bottom() <= words.top());
    });
    app.window(cx, |w, cx| w.click("result-web-large", cx));
    let file = dir.path().join("report.html");
    let path = file.to_str().unwrap().to_owned();
    assert_eq!(app.route(cx), Route::Reader { path, line: None });
}
