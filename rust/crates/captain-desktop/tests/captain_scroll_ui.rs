//! The Captain chat stays on its newest message when the panel's width changes under it.

#![cfg(any(target_os = "macos", captain_desktop_linux))]

mod support;

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn the_newest_message_stays_in_view_when_the_panel_narrows(cx: &mut TestAppContext) {
    // Mac mini 12/22: a Needs-you card appeared, the panel went from about 650 px to 240 px, and
    // the chat was left in the middle of the conversation.
    let mut data = support::sample();
    let asks = std::mem::take(&mut data.loose_asks);
    let app = support::open(cx, data);
    // The size of the Mac mini run: the chat goes from about 650 px to 240 px.
    cx.simulate_window_resize(
        app.handle.into(),
        gpui_kit::size(gpui_kit::px(900.), gpui_kit::px(640.)),
    );
    cx.run_until_parked();
    let items: Vec<_> = (0..30)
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
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    let newest_in_view = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let chat = w.find("captain-chat").bounds();
            let last = w.find("captain-msg-29").bounds();
            let (bottom, end) = (
                last.origin.y + last.size.height,
                chat.origin.y + chat.size.height,
            );
            (
                chat.size.width,
                bottom <= end + gpui_kit::px(1.) && bottom > chat.origin.y,
            )
        })
    };
    let (wide, seen) = newest_in_view(cx);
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
    let (narrow, seen) = newest_in_view(cx);
    assert!(
        narrow < wide,
        "the card column took width: {wide:?} -> {narrow:?}"
    );
    assert!(
        seen,
        "the newest message is still in view after the panel narrowed"
    );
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
