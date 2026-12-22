//! Headless test of reading Captain's conversation when the daemon does not answer at first. Real
//! frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

#[gpui_kit::test]
fn a_failed_read_of_the_conversation_is_tried_again_without_news(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(|_, _| Err(CaptainError::new(ErrorCode::Internal, "not up yet")));
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("captain-msg-0").is_none()));
    // The daemon answers now; Captain has no news.
    let page = json!({"nextCursor": null, "items": [{"id": "m_1", "runId": "r_1", "turnId": "t",
        "origin": "user", "kind": "user_text", "body": "你好", "ok": null,
        "createdAt": "2026-12-22T00:00:00Z"}]});
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    json!({})
                })
            });
        });
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-msg-0").label(), Some("你：你好"));
    });
}

/// The message is saved: a slow one would freeze the app at every start (C23).
#[gpui_kit::test]
fn a_message_of_one_long_word_shows(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let blob = "字".repeat(20_000);
    let page = json!({"nextCursor": null, "items": [{"id": "m_1", "runId": "r_1", "turnId": "t",
        "origin": "user", "kind": "user_text", "body": blob, "ok": null,
        "createdAt": "2026-12-22T00:00:00Z"}]});
    let began = std::time::Instant::now();
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    json!({})
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-msg-0").is_some());
    });
    assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
}
