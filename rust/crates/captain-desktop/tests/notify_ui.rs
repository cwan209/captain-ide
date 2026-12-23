//! System notifications: what they say, where a click goes, and when they are taken back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::app::{main_window, nav, notify};
use captain_desktop::store::model::Ask;
use gpui_kit::component::WindowExt;
use gpui_kit::{SystemNotificationResponse, TestAppContext};

/// Closed with its red button, the app had no window any more, and nothing brought one back.
#[gpui_kit::test]
fn a_closed_window_comes_back_where_it_was(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| w.remove_window());
    cx.run_until_parked();
    let count = |cx: &mut TestAppContext| cx.update(|cx| cx.windows().len());
    assert_eq!(count(cx), 0);
    let dir = tempfile::tempdir().unwrap();
    let place = dir.path().join("window.json");
    cx.update(|cx| main_window::install(place, cx));
    cx.run_until_parked();
    assert_eq!(count(cx), 1);
    cx.update(|cx| {
        nav::go(Route::task("t_a"), cx);
        let window = cx.windows()[0];
        window.update(cx, |_, w, _| w.remove_window()).unwrap();
    });
    cx.run_until_parked();
    assert_eq!(count(cx), 0);
    // The Dock icon, pressed twice.
    cx.update(|cx| {
        main_window::show(cx);
        main_window::show(cx);
    });
    cx.run_until_parked();
    assert_eq!(count(cx), 1);
    assert_eq!(app.route(cx), Route::task("t_a"));
    cx.update(main_window::show);
    cx.run_until_parked();
    assert_eq!(count(cx), 1);
}

/// A click only brought the app to the front, on whatever page was open.
#[gpui_kit::test]
fn a_click_on_a_notification_opens_its_task(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_app_identity("test", "Captain"));
    let app = support::open(cx, support::sample());
    cx.update(notify::start);
    let mut quiet = support::sample();
    quiet.loose_asks.clear();
    app.set_data(cx, quiet.clone());
    let mut asked = quiet.clone();
    asked.loose_asks.push(Ask {
        id: "a_new".into(),
        task_id: Some("t_a".into()),
        kind: "question".into(),
        body: "用哪个库？".into(),
        ..Ask::default()
    });
    app.set_data(cx, asked);
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].body.contains("用哪个库？"), "{shown:?}");
    let click = |cx: &mut TestAppContext| {
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: shown[0].tag.clone(),
            action_id: None,
        });
        cx.run_until_parked();
    };
    // Not behind a dialog that waits for an answer.
    app.window(cx, |w, cx| w.open_dialog(cx, |d, _, _| d.title("?")));
    click(cx);
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, WindowExt::close_dialog);
    click(cx);
    assert_eq!(app.route(cx), Route::task("t_a"));
    // Answered: nothing left to say.
    let before = cx.dismissed_system_notifications().len();
    app.set_data(cx, quiet);
    assert_eq!(cx.dismissed_system_notifications()[before..], ["ask-a_new"]);
}

/// What the daemon had posted while the app was closed would lie in Notification Center beside the
/// open app, which shows the cards.
#[gpui_kit::test]
fn opening_the_app_takes_back_what_was_posted_while_it_was_closed(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_app_identity("test", "Captain"));
    let app = support::open(cx, captain_desktop::store::model::Data::default());
    cx.update(notify::start);
    let mut waits = support::sample();
    waits.loose_asks.push(Ask {
        id: "a_night".into(),
        kind: "question".into(),
        ..Ask::default()
    });
    app.set_data(cx, waits);
    let gone = cx.dismissed_system_notifications();
    for tag in ["asks", "ask-a_night"] {
        assert!(gone.iter().any(|t| t == tag), "{gone:?}");
    }
    assert!(cx.shown_system_notifications().is_empty());
}
