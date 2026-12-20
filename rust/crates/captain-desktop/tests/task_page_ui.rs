//! Headless tests of the task page inside the real frame: tabs, tree, terminal column and the
//! shared right-click menu, on a fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

fn open_task(cx: &mut TestAppContext, id: &str) -> support::TestApp {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::task(id));
    app
}

#[gpui_kit::test]
fn page_shows_tree_terminal_and_tabs(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, _| {
        assert!(w.try_find("task-page").is_some());
        assert!(w.try_find("task-row-t_root").is_some());
        assert!(w.try_find("task-row-t_a").is_some());
        // No run yet: the terminal column says how to start one.
        assert!(w.try_find("term-empty").is_some());
        assert!(
            w.find("term-title")
                .label()
                .unwrap_or("")
                .contains("写测试")
        );
    });
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    assert_eq!(
        app.route(cx),
        Route::Task {
            id: "t_b".into(),
            tab: TaskTab::Plan,
        }
    );
    // Every tab shows its line's view, and 工作区 comes back with its terminal column.
    for tab in ["tab-code", "tab-report", "tab-trial", "tab-work"] {
        app.window(cx, |w, cx| w.click(tab, cx));
    }
    app.window(cx, |w, _| assert!(w.try_find("term-empty").is_some()));
}

#[gpui_kit::test]
fn right_click_start_calls_run_start(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    let before = app.window(cx, |w, _| w.find("task-row-t_b").bounds());
    app.window(cx, |w, cx| w.right_click("task-row-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "启动 run", cx));
    // The outcome shows in the tab bar; the tree row stays where the pointer was.
    app.window(cx, |w, _| {
        assert!(w.try_find("task-notice").is_some());
        assert_eq!(w.find("task-row-t_b").bounds(), before);
    });
    let calls = app.calls(cx);
    assert!(
        calls.iter().any(|c| c.method == "run.start"),
        "calls: {calls:?}"
    );
}

#[gpui_kit::test]
fn tree_button_opens_the_diagram(cx: &mut TestAppContext) {
    let app = open_task(cx, "t_b");
    app.window(cx, |w, cx| w.click("task-tree", cx));
    assert_eq!(app.route(cx), Route::Tree { id: "t_b".into() });
}
