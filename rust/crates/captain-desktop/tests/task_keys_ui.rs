//! Headless tests of the keys that switch tasks: ⌥⌘↑ / ⌥⌘↓, whatever has the keyboard.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::app::task_keys::KEYS;
use captain_desktop::store::model::Run;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};

const UP: &str = KEYS[0];
const DOWN: &str = KEYS[1];

fn tab(id: &str, tab: TaskTab) -> Route {
    Route::Task { id: id.into(), tab }
}

fn press(app: &support::TestApp, cx: &mut TestAppContext, key: &str) -> Route {
    app.window(cx, |w, cx| w.press(key, cx));
    app.route(cx)
}

#[gpui_kit::test]
fn up_and_down_follow_the_rows_and_open_the_next_tree(cx: &mut TestAppContext) {
    let mut data = support::sample();
    data.nodes
        .push(support::node("t_other", None, "整理文档", "todo"));
    data.nodes
        .push(support::node("t_o1", Some("t_other"), "改 README", "todo"));
    let app = support::open(cx, data);
    // From Home, to the task the sidebar is on.
    let root = tab("t_root", TaskTab::Tree);
    assert_eq!(press(&app, cx, DOWN), root);
    assert_eq!(press(&app, cx, UP), root);
    for to in [
        Route::task("t_a"),
        Route::task("t_b"),
        tab("t_other", TaskTab::Tree),
        Route::task("t_o1"),
        Route::task("t_o1"),
    ] {
        assert_eq!(press(&app, cx, DOWN), to);
    }
    assert_eq!(press(&app, cx, UP), tab("t_other", TaskTab::Tree));
    assert_eq!(press(&app, cx, UP), root);
}

#[gpui_kit::test]
fn the_row_gone_to_is_scrolled_into_view(cx: &mut TestAppContext) {
    let mut data = support::sample();
    for i in 0..60 {
        data.nodes
            .push(support::node(&format!("t_{i}"), None, "整理文档", "todo"));
    }
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_59"));
    app.window(cx, |_, _| ());
    for _ in 0..90 {
        cx.executor().advance_clock(Duration::from_micros(16_667));
        cx.update_window(app.handle.into(), |_, w, cx| {
            w.simulate_next_frame(cx);
        })
        .expect("window open");
        cx.run_until_parked();
    }
    app.window(cx, |w, _| {
        let (row, list) = (w.find("task-t_59").bounds(), w.find("sidebar").bounds());
        assert!(
            row.top() >= list.top() && row.bottom() <= w.find("sidebar-library").bounds().top()
        );
        assert!(w.try_find("task-t_0").is_none());
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        let (row, list) = (w.find("task-t_root").bounds(), w.find("sidebar").bounds());
        assert!(row.top() >= list.top());
    });
}

#[gpui_kit::test]
fn they_work_from_an_agents_terminal(cx: &mut TestAppContext) {
    let mut data = support::sample();
    let node = data.nodes.iter_mut().find(|n| n.id == "t_a").unwrap();
    node.current_run_id = Some("r_1".into());
    let run = Run {
        id: "r_1".into(),
        task_id: Some("t_a".into()),
        state: "working".into(),
        role: "worker".into(),
        ..Run::default()
    };
    data.runs.insert("r_1".into(), run);
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_b"));
    for (key, to) in [(UP, "t_root"), (DOWN, "t_b")] {
        app.go(cx, Route::task("t_a"));
        app.window(cx, |w, cx| w.click("term-pane", cx));
        app.window(cx, |w, _| {
            assert_eq!(w.find("term-pane").focused(), Some(true));
        });
        let Route::Task { id, .. } = press(&app, cx, key) else {
            panic!("not a task");
        };
        assert_eq!(id, to, "{key}");
    }
}
