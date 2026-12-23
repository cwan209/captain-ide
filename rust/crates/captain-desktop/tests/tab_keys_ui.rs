//! Headless tests of ⌘1, ⌘2, …: the task page's tabs in the order shown, whatever has the keys.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::app::tab_keys::KEYS;
use captain_desktop::store::model::Run;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

fn at(tab: TaskTab) -> Route {
    Route::Task {
        id: "t_b".into(),
        tab,
    }
}

/// `t_b` with an agent at work, so its page has a live terminal and the box under it.
fn with_agent(cx: &mut TestAppContext) -> support::TestApp {
    let mut data = support::sample();
    let node = data.nodes.iter_mut().find(|n| n.id == "t_b").unwrap();
    node.current_run_id = Some("r_1".into());
    data.runs.insert(
        "r_1".into(),
        Run {
            id: "r_1".into(),
            task_id: Some("t_b".into()),
            state: "working".into(),
            role: "worker".into(),
            ..Run::default()
        },
    );
    let app = support::open(cx, data);
    app.go(cx, Route::task("t_b"));
    app
}

#[gpui_kit::test]
fn each_digit_opens_the_tab_in_that_place(cx: &mut TestAppContext) {
    let app = with_agent(cx);
    // Last to first, so every press has to move.
    let shown: Vec<_> = TaskTab::shown(false).enumerate().collect();
    for (i, tab) in shown.into_iter().rev() {
        app.window(cx, |w, cx| w.press(KEYS[i], cx));
        assert_eq!(app.route(cx), at(tab), "{}", KEYS[i]);
    }
    // No tab in that place: nothing moves.
    app.window(cx, |w, cx| w.press(KEYS[8], cx));
    assert_eq!(app.route(cx), at(TaskTab::Work));
    // A main task has its tree first, which moves the others by one.
    app.go(cx, Route::task("t_root"));
    for (key, tab) in [(KEYS[2], TaskTab::Result), (KEYS[0], TaskTab::Tree)] {
        app.window(cx, |w, cx| w.press(key, cx));
        let id = "t_root".into();
        assert_eq!(app.route(cx), Route::Task { id, tab });
    }
}

#[gpui_kit::test]
fn they_work_from_the_terminal_and_the_box_under_it(cx: &mut TestAppContext) {
    let app = with_agent(cx);
    let plan = TaskTab::shown(false)
        .position(|t| t == TaskTab::Plan)
        .unwrap();
    let work = TaskTab::shown(false)
        .position(|t| t == TaskTab::Work)
        .unwrap();
    let terminal = |cx: &mut TestAppContext| app.window(cx, |w, _| w.find("term-pane").focused());
    app.window(cx, |w, cx| w.click("term-pane", cx));
    assert_eq!(terminal(cx), Some(true));
    app.window(cx, |w, cx| w.press(KEYS[plan], cx));
    assert_eq!(app.route(cx), at(TaskTab::Plan));
    // Back, and the terminal has the keys again: the plan page had taken them.
    app.window(cx, |w, cx| w.press(KEYS[work], cx));
    assert_eq!(terminal(cx), Some(true));
    // From the box, with words in it.
    app.window(cx, |w, cx| w.click("term-input", cx));
    app.window(cx, |w, cx| w.input("草稿", cx));
    app.window(cx, |w, cx| w.press(KEYS[plan], cx));
    assert_eq!(app.route(cx), at(TaskTab::Plan));
}

#[gpui_kit::test]
fn other_pages_ignore_them(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.go(cx, Route::Settings);
    app.window(cx, |w, cx| w.press(KEYS[1], cx));
    assert_eq!(app.route(cx), Route::Settings);
}
