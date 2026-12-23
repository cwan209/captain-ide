//! Headless tests of the keys that switch tasks: ⌥⌘↑ / ⌥⌘↓ and ⌃Tab, whatever has the keyboard.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::app::task_keys::KEYS;
use captain_desktop::store::model::Run;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, Modifiers, TestAppContext};

const UP: &str = KEYS[0];
const DOWN: &str = KEYS[1];
const LAST: &str = KEYS[2];
const LAST_BACK: &str = KEYS[3];

fn tab(id: &str, tab: TaskTab) -> Route {
    Route::Task { id: id.into(), tab }
}

fn press(app: &support::TestApp, cx: &mut TestAppContext, key: &str) -> Route {
    app.window(cx, |w, cx| w.press(key, cx));
    app.route(cx)
}

/// ⌃ down or up, and time for the app to see it.
fn hold(app: &support::TestApp, cx: &mut TestAppContext, control: bool) {
    let held = Modifiers {
        control,
        ..Modifiers::default()
    };
    app.window(cx, |w, cx| w.change_modifiers(held, cx));
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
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
        let (row, new) = (w.find("task-t_59").bounds(), w.find("sidebar-new").bounds());
        assert!(
            row.top() >= new.bottom() && row.bottom() <= w.find("sidebar-library").bounds().top()
        );
        assert!(w.try_find("task-t_0").is_none());
    });
    app.go(cx, Route::task("t_root"));
    app.window(cx, |_, _| ());
    app.window(cx, |w, _| {
        let (row, new) = (
            w.find("task-t_root").bounds(),
            w.find("sidebar-new").bounds(),
        );
        assert!(row.top() >= new.bottom());
    });
}

#[gpui_kit::test]
fn control_tab_goes_back_and_forth_and_further_while_held(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let plan = tab("t_a", TaskTab::Plan);
    app.go(cx, Route::task("t_root"));
    app.go(cx, plan.clone());
    app.go(cx, Route::task("t_b"));
    hold(&app, cx, true);
    assert_eq!(press(&app, cx, LAST), plan);
    hold(&app, cx, false);
    hold(&app, cx, true);
    assert_eq!(press(&app, cx, LAST), Route::task("t_b"));
    hold(&app, cx, false);
    // Held for two presses, then one the other way.
    hold(&app, cx, true);
    assert_eq!(press(&app, cx, LAST), plan);
    hold(&app, cx, true);
    assert_eq!(press(&app, cx, LAST), Route::task("t_root"));
    assert_eq!(press(&app, cx, LAST_BACK), plan);
    hold(&app, cx, false);
    // From Home, to the task looked at last.
    app.go(cx, Route::Home);
    assert_eq!(press(&app, cx, LAST), plan);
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
    for (key, to) in [(LAST, "t_b"), (DOWN, "t_b")] {
        app.go(cx, Route::task("t_a"));
        app.window(cx, |w, cx| w.click("term-pane", cx));
        app.window(cx, |w, _| {
            assert_eq!(w.find("term-pane").focused(), Some(true));
        });
        assert_eq!(press(&app, cx, key), Route::task(to), "{key}");
    }
}

/// ⌘N over an open question went to the new task's page behind it: the words typed went there and
/// Escape no longer closed the question (exploration, 12/23).
#[gpui_kit::test]
fn no_page_key_moves_the_page_under_a_question(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.right_click("task-t_b", cx));
    app.window(cx, |w, cx| support::click_label(w, "归档…", cx));
    let asks = |cx: &mut TestAppContext| app.window(cx, |w, _| w.try_find("cancel").is_some());
    assert!(asks(cx));
    for key in ["secondary-n", "secondary-,", "secondary-0", DOWN, LAST] {
        assert_eq!(press(&app, cx, key), Route::Home, "{key}");
        assert!(asks(cx), "{key}");
    }
    app.window(cx, |w, cx| w.press("escape", cx));
    assert!(!asks(cx));
    assert_eq!(press(&app, cx, "secondary-n"), Route::NewTask);
}
