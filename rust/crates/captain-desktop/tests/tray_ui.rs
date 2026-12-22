//! Headless tests of the tray: the cards that wait on the person, on any page.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use support::{TestApp, open};

fn shows(app: &TestApp, cx: &mut TestAppContext, id: &'static str) -> bool {
    app.window(cx, |w, _| w.try_find(id).is_some())
}

#[gpui_kit::test]
fn a_card_is_answered_without_leaving_the_page(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    app.go(cx, Route::Settings);
    assert!(
        !shows(&app, cx, "tray"),
        "another page starts with its width"
    );
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.window(cx, |w, cx| w.click("ask-a_1-0", cx));
    assert!(app.calls(cx).iter().any(|c| c.method == "ask.decide"));
    assert_eq!(app.route(cx), Route::Settings);
}

#[gpui_kit::test]
fn the_title_bar_and_the_cross_close_it(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    assert!(
        shows(&app, cx, "tray"),
        "Home opens it when something waits"
    );
    app.window(cx, |w, cx| w.click("tray-close", cx));
    assert!(!shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert!(shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    assert!(!shows(&app, cx, "tray"));
}

#[gpui_kit::test]
fn a_task_keeps_it_open_from_tab_to_tab(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    let tab = |tab| Route::Task {
        id: "t_b".into(),
        tab,
    };
    app.go(cx, tab(TaskTab::Work));
    assert!(!shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.go(cx, tab(TaskTab::Report));
    assert!(shows(&app, cx, "tray"));
    app.go(cx, Route::Archive);
    assert!(!shows(&app, cx, "tray"));
}

/// The first card to come opens it on Home, and the person goes on typing where they were.
#[gpui_kit::test]
fn a_card_that_comes_opens_it_on_home_and_leaves_the_keyboard(cx: &mut TestAppContext) {
    let mut quiet = support::sample();
    quiet.loose_asks.clear();
    let app = open(cx, quiet);
    assert!(!shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.input("你好", cx));
    app.set_data(cx, support::sample());
    assert!(shows(&app, cx, "tray"));
    app.window(cx, |w, cx| w.input("呀", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.calls(cx);
    assert!(
        sent.iter().any(|c| c.params.to_string().contains("你好呀")),
        "{sent:?}"
    );
}
