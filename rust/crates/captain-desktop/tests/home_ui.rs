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
    app.go(cx, Route::Home);
    app.window(cx, |w, cx| w.click("home-tree-t_root", cx));
    assert_eq!(
        app.route(cx),
        Route::Tree {
            id: "t_root".into()
        }
    );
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

#[gpui_kit::test]
fn captain_panel_titles_its_state_and_widens_to_the_page(cx: &mut TestAppContext) {
    use captain_desktop::store::model::{Captain, CaptainRun, Run};
    let mut data = support::sample();
    data.captain = Some(Captain {
        mode: "terminal".into(),
        run: Some(CaptainRun {
            state: "idle".into(),
            model: "opus".into(),
            ctx_pct: Some(12.0),
            ..CaptainRun::default()
        }),
        ..Captain::default()
    });
    data.runs.insert(
        "r_cap".into(),
        Run {
            id: "r_cap".into(),
            role: "captain".into(),
            ..Run::default()
        },
    );
    let app = support::open(cx, data);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-title").label(),
            Some("Captain ○ 空闲 opus · ctx 12%")
        );
    });
    app.window(cx, |w, cx| w.click("captain-wide", cx));
    app.window(cx, |w, _| assert!(w.try_find("home-tasks").is_none()));
    app.window(cx, |w, cx| w.click("captain-wide", cx));
    app.window(cx, |w, _| assert!(w.try_find("home-tasks").is_some()));
}

#[gpui_kit::test]
fn a_task_row_right_click_opens_the_sidebars_task_menu(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.right_click("home-task-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "标为卡住", cx));
    let calls = app.calls(cx);
    let last = calls.last().expect("a call");
    assert_eq!(last.method, "task.update");
    assert_eq!(last.params["id"], "t_root");
    app.window(cx, |w, _| assert!(w.try_find("home-notice").is_some()));
    // A form opens on the task's page, which owns it.
    app.window(cx, |w, cx| w.right_click("home-task-t_root", cx));
    app.window(cx, |w, cx| support::click_label(w, "加子任务…", cx));
    assert_eq!(app.route(cx), Route::task("t_root"));
}
