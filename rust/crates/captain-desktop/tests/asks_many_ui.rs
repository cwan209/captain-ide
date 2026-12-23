//! Headless tests of many Needs-you cards: the keys never answer a card out of sight, and words
//! written for a card that was answered elsewhere stay.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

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

/// The app on Home with the person at the tray's cards: opened by itself, it leaves the keyboard to
/// the chat.
fn at_the_cards(cx: &mut TestAppContext, d: Data) -> support::TestApp {
    let app = support::open(cx, d);
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app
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

/// Of two questions the closed one said only "Captain asks you" (exploratory 12/23).
#[gpui_kit::test]
fn a_closed_card_shows_its_question(cx: &mut TestAppContext) {
    let mut d = many();
    d.loose_asks.truncate(2);
    d.loose_asks[1].body = "发布说明写中文还是英文？".into();
    let app = at_the_cards(cx, d);
    let gist = |cx: &mut TestAppContext, i: usize| {
        app.window(cx, |w, _| {
            w.try_find(format!("ask-a_{i}-gist"))
                .and_then(|g| g.label().map(str::to_owned))
        })
    };
    assert_eq!(gist(cx, 0), None);
    assert_eq!(gist(cx, 1).as_deref(), Some("发布说明写中文还是英文？"));
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    assert!(gist(cx, 0).is_some());
    assert_eq!(gist(cx, 1), None);
}

/// `]` opened a card below the window and the next key answered it unseen (12/22).
#[gpui_kit::test]
fn a_number_answers_no_card_out_of_sight(cx: &mut TestAppContext) {
    let app = at_the_cards(cx, many());
    let page = "tray-cards";
    let press = |cx: &mut TestAppContext, key: &str| {
        app.window(cx, |w, cx| w.press(key, cx));
        support::wait(cx, 400);
    };
    assert!(in_view(&app, cx, page, 0) && !in_view(&app, cx, page, 15));
    for i in 1..=15 {
        press(cx, "]");
        assert!(in_view(&app, cx, page, i), "card {i}");
    }
    assert!(!in_view(&app, cx, page, 0));
    // Scrolled away by hand: the key only brings the card back.
    wheel(&app, cx, page, 5000.);
    assert!(in_view(&app, cx, page, 0) && !in_view(&app, cx, page, 15));
    press(cx, "1");
    assert!(in_view(&app, cx, page, 15));
    support::wait(cx, 4000);
    assert!(app.calls(cx).iter().all(|c| c.method != "ask.decide"));
    press(cx, "1");
    support::wait(cx, 4000);
    let sent = app.calls(cx);
    let sent: Vec<_> = sent.iter().filter(|c| c.method == "ask.decide").collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].params["id"], "a_15");
}

/// A busy app drew the card half open and then looked no more: its buttons stayed below the window
/// (Mac mini 12/23).
#[gpui_kit::test]
fn a_card_opened_while_the_app_is_slow_ends_in_view(cx: &mut TestAppContext) {
    let mut d = many();
    // Every other card is much taller than the one that closes above it.
    for ask in d.loose_asks.iter_mut().skip(1).step_by(2) {
        ask.kind = "question".into();
        ask.options = (0..4)
            .map(|i| format!("{i} {}", "很长的选项".repeat(6)))
            .collect();
    }
    let app = at_the_cards(cx, d);
    let page = "tray-cards";
    for i in 1..=15 {
        app.window(cx, |w, cx| w.press("]", cx));
        // One late frame, then the usual ones.
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
        support::wait(cx, 200);
        assert!(in_view(&app, cx, page, i), "card {i}");
    }
    // The person scrolls while the next one opens: it does not pull the page back.
    app.window(cx, |w, cx| w.press("]", cx));
    support::wait(cx, 50);
    wheel(&app, cx, page, 5000.);
    support::wait(cx, 1000);
    assert!(in_view(&app, cx, page, 0));
}

/// The card answered elsewhere took the half-written answer with it (12/22).
#[gpui_kit::test]
fn words_for_a_card_answered_elsewhere_stay(cx: &mut TestAppContext) {
    let app = support::open(cx, many());
    app.window(cx, |w, cx| w.click("ask-a_1-head", cx));
    support::wait(cx, 400);
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("别动生产库", cx));
    let mut d = many();
    d.loose_asks.remove(1);
    app.set_data(cx, d);
    app.window(cx, |w, _| {
        let left = w.find("ask-a_1-left");
        assert!(left.label().unwrap().contains("没有发出去"));
        // In its card's place.
        assert!(left.bounds().top() > w.find("ask-a_0").bounds().top());
        assert!(left.bounds().top() < w.find("ask-a_2").bounds().top());
    });
    // Still typing: letters are words, and Enter has nothing to answer.
    app.window(cx, |w, cx| w.press("y", cx));
    app.window(cx, |w, cx| w.press("y", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    assert!(app.calls(cx).iter().all(|c| !c.method.starts_with("ask.")));
    // Another card's box does not replace them.
    app.window(cx, |w, cx| w.click("ask-a_2-head", cx));
    support::wait(cx, 400);
    app.window(cx, |w, cx| w.click("ask-a_2-1", cx));
    app.window(cx, |w, cx| w.click("ask-a_1-left-copy", cx));
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert!(copied.unwrap().starts_with("别动生产库"));
    app.window(cx, |w, cx| w.click("ask-a_1-left-close", cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("ask-a_1-left").is_none());
        assert!(w.try_find("ask-a_2-input").is_some());
    });
}

/// The last card going must not take the words with it.
#[gpui_kit::test]
fn the_tray_shows_the_words_when_no_card_is_left(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    app.window(cx, |w, cx| w.click("ask-a_1-1", cx));
    app.window(cx, |w, cx| w.input("等一下", cx));
    let mut d = support::sample();
    d.loose_asks.clear();
    app.set_data(cx, d);
    app.window(cx, |w, cx| w.click("ask-a_1-left-close", cx));
    app.window(cx, |w, _| assert!(w.try_find("asks-empty").is_some()));
}

/// In a small window, whatever happens around the open card (Mac mini 12/23, 900×700).
#[gpui_kit::test]
fn the_open_card_stays_in_view_until_the_person_scrolls(cx: &mut TestAppContext) {
    let app = at_the_cards(cx, many());
    let page = "tray-cards";
    for _ in 0..12 {
        app.window(cx, |w, cx| w.press("]", cx));
        support::wait(cx, 400);
    }
    // More cards come above it, late: a daemon that started again.
    let mut d = many();
    for i in 0..5 {
        let mut ask = d.loose_asks[0].clone();
        ask.id = format!("a_new{i}");
        d.loose_asks.insert(0, ask);
    }
    support::wait(cx, 5000);
    app.set_data(cx, d);
    support::wait(cx, 400);
    assert!(in_view(&app, cx, page, 12));
    // The tray is closed and opened again.
    app.window(cx, |w, cx| w.click("needs-you", cx));
    app.window(cx, |w, cx| w.click("needs-you", cx));
    support::wait(cx, 400);
    assert!(in_view(&app, cx, page, 12));
    // Cards that come do not pull back a person who reads another one.
    wheel(&app, cx, page, 5000.);
    app.set_data(cx, many());
    support::wait(cx, 400);
    assert!(!in_view(&app, cx, page, 12));
}

/// Taller than the window: it opens at its top, by its heading.
#[gpui_kit::test]
fn a_card_taller_than_the_window_shows_from_its_top(cx: &mut TestAppContext) {
    let mut d = many();
    d.loose_asks[1].kind = "question".into();
    d.loose_asks[1].options = (0..4)
        .map(|i| format!("{i} {}", "很长".repeat(200)))
        .collect();
    let app = at_the_cards(cx, d);
    app.window(cx, |w, cx| w.press("]", cx));
    support::wait(cx, 400);
    app.window(cx, |w, _| {
        let (page, card) = (w.find("tray-cards").bounds(), w.find("ask-a_1").bounds());
        assert!(card.size.height > page.size.height);
        let below = card.top() - page.top();
        assert!(below >= px(0.) && below < px(20.), "{below:?}");
    });
}

/// The box for a reason opens at the end of the card; with a tall one that is what shows.
#[gpui_kit::test]
fn the_box_of_a_card_taller_than_the_window_shows(cx: &mut TestAppContext) {
    let mut d = many();
    d.loose_asks[1].body = "很长的说明".repeat(300);
    let app = at_the_cards(cx, d);
    app.window(cx, |w, cx| w.press("]", cx));
    support::wait(cx, 600);
    app.window(cx, |w, cx| w.press("2", cx));
    support::wait(cx, 600);
    app.window(cx, |w, _| {
        let (page, card) = (w.find("tray-cards").bounds(), w.find("ask-a_1").bounds());
        assert!(card.size.height > page.size.height);
        let input = w.find("ask-a_1-input").bounds();
        assert!(input.top() >= page.top() && input.bottom() <= page.bottom());
    });
}
