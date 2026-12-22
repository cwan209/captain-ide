//! Headless tests of many Needs-you cards: the keys never answer a card out of sight.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::store::model::Data;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{PlatformInput, ScrollDelta, ScrollEvent, TestAppContext, point, px};

/// `sample` with twenty cards, more than the window shows.
fn many() -> Data {
    let mut d = support::sample();
    let one = d.loose_asks.remove(0);
    d.loose_asks = (0..20)
        .map(|i| {
            let mut ask = one.clone();
            ask.id = format!("a_{i}");
            ask
        })
        .collect();
    d
}

/// All of card `i` is inside the box that scrolls.
fn in_view(app: &support::TestApp, cx: &mut TestAppContext, page: &'static str, i: usize) -> bool {
    app.window(cx, |w, _| {
        let page = w.find(page).bounds();
        w.try_find(format!("ask-a_{i}")).is_some_and(|c| {
            let c = c.bounds();
            c.top() >= page.top() && c.bottom() <= page.bottom()
        })
    })
}

fn wheel(app: &support::TestApp, cx: &mut TestAppContext, page: &'static str, dy: f32) {
    let position = app.window(cx, |w, _| w.find(page).bounds().center());
    let ev = ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        ..ScrollEvent::default()
    };
    app.window(cx, |w, cx| w.dispatch_event(PlatformInput::Scroll(ev), cx));
}

/// `]` selected a card below the window and the next key answered it unseen (12/22).
fn keys_follow_the_card(cx: &mut TestAppContext, route: Route, page: &'static str) {
    let app = support::open(cx, many());
    app.go(cx, route);
    let press = |cx: &mut TestAppContext, key: &str| app.window(cx, |w, cx| w.press(key, cx));
    assert!(in_view(&app, cx, page, 0) && !in_view(&app, cx, page, 12));
    for i in 1..=12 {
        press(cx, "]");
        assert!(in_view(&app, cx, page, i), "card {i}");
    }
    assert!(!in_view(&app, cx, page, 0));
    // Scrolled away by hand: the key only brings the card back.
    wheel(&app, cx, page, 5000.);
    assert!(in_view(&app, cx, page, 0) && !in_view(&app, cx, page, 12));
    press(cx, "y");
    assert!(in_view(&app, cx, page, 12));
    // Scrolled away between the two presses, too.
    press(cx, "y");
    wheel(&app, cx, page, 5000.);
    press(cx, "y");
    assert!(app.calls(cx).iter().all(|c| c.method != "ask.decide"));
    press(cx, "y");
    press(cx, "y");
    let sent = app.calls(cx);
    let sent: Vec<_> = sent.iter().filter(|c| c.method == "ask.decide").collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].params["id"], "a_12");
    // That card goes; the keys are back on the first one, which is out of sight.
    let mut d = many();
    d.loose_asks.remove(12);
    app.set_data(cx, d);
    press(cx, "y");
    assert!(in_view(&app, cx, page, 0));
    let sent = app.calls(cx);
    assert_eq!(sent.iter().filter(|c| c.method == "ask.decide").count(), 1);
}

#[gpui_kit::test]
fn keys_follow_the_card_on_the_needs_you_page(cx: &mut TestAppContext) {
    keys_follow_the_card(cx, Route::NeedsYou, "needs-you-page");
}

#[gpui_kit::test]
fn keys_follow_the_card_on_home(cx: &mut TestAppContext) {
    keys_follow_the_card(cx, Route::Home, "home-needs-you");
}
