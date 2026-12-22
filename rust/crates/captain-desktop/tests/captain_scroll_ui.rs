//! The Captain chat stays on its newest message when the panel's width changes under it.

#![cfg(any(target_os = "macos", captain_desktop_linux))]

mod support;

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn the_newest_message_stays_in_view_when_the_panel_narrows(cx: &mut TestAppContext) {
    let (before, after) = newest_stays_in_view(cx, 1100.);
    assert!(after.width < before.width, "{before:?} -> {after:?}");
}

/// Below 1080 px the cards go above the chat, so it loses height instead of width.
#[gpui_kit::test]
fn the_newest_message_stays_in_view_when_cards_go_above_the_chat(cx: &mut TestAppContext) {
    let (before, after) = newest_stays_in_view(cx, 900.);
    assert!(after.height < before.height, "{before:?} -> {after:?}");
}

/// The chat's size before and after a card appears beside or above it.
fn newest_stays_in_view(
    cx: &mut TestAppContext,
    width: f32,
) -> (
    gpui_kit::Size<gpui_kit::Pixels>,
    gpui_kit::Size<gpui_kit::Pixels>,
) {
    // Mac mini 12/22: a Needs-you card appeared, the panel went from about 650 px to 240 px, and
    // the chat was left in the middle of the conversation.
    let mut data = support::sample();
    let asks = std::mem::take(&mut data.loose_asks);
    let app = support::open(cx, data);
    cx.simulate_window_resize(
        app.handle.into(),
        gpui_kit::size(gpui_kit::px(width), gpui_kit::px(640.)),
    );
    cx.run_until_parked();
    talk(&app, cx, 0..30, 1);
    let newest_in_view = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let chat = w.find("captain-chat").bounds();
            // Far out of view it is not laid out at all.
            let Some(last) = w.try_find("captain-msg-29") else {
                return (chat.size, false);
            };
            let last = last.bounds();
            let (bottom, end) = (
                last.origin.y + last.size.height,
                chat.origin.y + chat.size.height,
            );
            (
                chat.size,
                bottom <= end + gpui_kit::px(1.) && bottom > chat.origin.y,
            )
        })
    };
    let (before, seen) = newest_in_view(cx);
    assert!(seen, "the newest message is in view at first");
    // Read further up, then back down to the end in one long fling.
    scroll(&app, cx, 600.);
    assert!(
        !newest_in_view(cx).1,
        "scrolled up, the newest is out of view"
    );
    scroll(&app, cx, -5000.);
    assert!(newest_in_view(cx).1, "back at the end");

    let mut d = app.store.read_with(cx, |s, _| s.data().clone());
    d.loose_asks = asks;
    app.set_data(cx, d);
    cx.run_until_parked();
    let (after, seen) = newest_in_view(cx);
    assert!(
        seen,
        "the newest message is still in view after the panel narrowed"
    );
    (before, after)
}

fn scroll(app: &support::TestApp, cx: &mut TestAppContext, dy: f32) {
    let at = app.window(cx, |w, _| w.find("captain-chat").bounds().center());
    let ev = gpui_kit::ScrollEvent {
        position: at,
        delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(dy))),
        ..gpui_kit::ScrollEvent::default()
    };
    app.window(cx, |window, cx| {
        window.dispatch_event(gpui_kit::PlatformInput::Scroll(ev), cx);
    });
    cx.run_until_parked();
}

/// Captain's history holds these messages, from the `bump`th read on.
fn talk(app: &support::TestApp, cx: &mut TestAppContext, n: std::ops::Range<usize>, bump: u64) {
    let items: Vec<_> = n
        .map(|n| {
            serde_json::json!({"id": format!("m_{n}"), "runId": "r_1", "turnId": format!("t_{n}"),
                "origin": if n % 2 == 0 { "user" } else { "agent" },
                "kind": if n % 2 == 0 { "user_text" } else { "assistant_text" },
                "body": format!("Message number {n}, long enough to wrap onto more lines once \
                    the panel is narrow: the words keep going for a while."),
                "ok": null, "createdAt": "2026-12-22T00:00:00Z"})
        })
        .collect();
    let page = serde_json::json!({"nextCursor": null, "items": items});
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    serde_json::json!({})
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), bump);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
}

/// The messages laid out, with where each begins.
fn laid_out(
    app: &support::TestApp,
    cx: &mut TestAppContext,
    of: usize,
) -> Vec<(usize, gpui_kit::Pixels)> {
    app.window(cx, |w, _| {
        (0..of)
            .filter_map(|i| {
                let message = w.try_find(format!("captain-msg-{i}"))?;
                Some((i, message.bounds().origin.y))
            })
            .collect()
    })
}

#[gpui_kit::test]
fn a_long_conversation_lays_out_only_what_is_in_view(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    talk(&app, cx, 0..400, 1);
    let seen = laid_out(&app, cx, 400);
    assert_eq!(seen.last().map(|(i, _)| *i), Some(399));
    assert!(seen.len() < 30, "{} messages laid out", seen.len());
}

#[gpui_kit::test]
fn a_new_message_does_not_move_what_is_being_read(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    talk(&app, cx, 0..40, 1);
    scroll(&app, cx, 900.);
    let before = laid_out(&app, cx, 40);
    // The page is full: the oldest left as the new one came, so each is one place further up.
    talk(&app, cx, 1..41, 2);
    let after: Vec<_> = laid_out(&app, cx, 40)
        .into_iter()
        .map(|(i, y)| (i + 1, y))
        .collect();
    assert_eq!(after, before);
    // Back at the newest with one click.
    app.window(cx, |w, cx| {
        let list = gpui_kit::ElementId::from("captain-list");
        w.click((list, "jump-to-latest"), cx);
    });
    cx.run_until_parked();
    let newest = laid_out(&app, cx, 40).last().map(|(i, _)| *i);
    assert_eq!(newest, Some(39));
}
