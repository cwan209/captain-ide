//! Headless tests of Home (line H): the Needs-you cards come first, then one row per main task;
//! a click selects a row, a double click opens its page. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn home_shows_the_cards_and_rows_open_on_double_click(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_1").label(), Some("要你允许 · 加重试"));
        // Only main tasks are rows.
        assert!(w.try_find("home-task-t_a").is_none());
        assert_eq!(
            w.find("home-task-t_root").label(),
            Some("重写登录流程 · 进行中")
        );
    });
    app.window(cx, |w, cx| w.click("home-task-t_root", cx));
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, cx| w.double_click("home-task-t_root", cx));
    assert_eq!(app.route(cx), Route::task("t_root"));
}

#[gpui_kit::test]
fn an_empty_home_says_what_to_do(cx: &mut TestAppContext) {
    let mut d = support::sample();
    d.nodes.clear();
    d.loose_asks.clear();
    let app = support::open(cx, d);
    app.window(cx, |w, _| {
        assert!(w.try_find("asks-empty").is_some());
        assert!(w.try_find("home-tasks").is_some());
    });
}
