//! Headless tests of answers just given: they go out at once, and what brings the card back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod support;

use captain_desktop::views::asks::card::{Act, cards};
use captain_desktop::views::asks::held;
use captain_protocol::{CaptainError, ErrorCode};

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use support::{TestApp, open};

/// In steps: the strip's timer starts again after each of its own.
fn wait(cx: &mut TestAppContext, ms: u64) {
    for _ in 0..ms / 50 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
    }
}

/// Presses 允许 on the sample's card.
fn allow(app: &TestApp, cx: &mut TestAppContext) {
    cx.update(|cx| {
        let card = cards(app.store.read(cx).data()).remove(0);
        let Act::Call(send) = card.buttons[0].act.clone() else {
            panic!("allow is a call");
        };
        held::answer(&card, send, None, cx);
    });
    cx.run_until_parked();
}

fn sent(app: &TestApp, cx: &mut TestAppContext) -> usize {
    let calls = app.calls(cx);
    calls.iter().filter(|c| c.method == "ask.decide").count()
}

fn waiting(app: &TestApp, cx: &mut TestAppContext) -> usize {
    cx.update(|cx| held::waiting(app.store.read(cx).data(), cx))
}

fn label(app: &TestApp, cx: &mut TestAppContext, id: &'static str) -> String {
    app.window(cx, |w, _| {
        let found = w.try_find(id);
        found
            .and_then(|e| e.label().map(str::to_owned))
            .unwrap_or_default()
    })
}

#[gpui_kit::test]
fn an_answer_goes_out_and_counts_at_once(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    allow(&app, cx);
    assert_eq!(sent(&app, cx), 1);
    assert_eq!(waiting(&app, cx), 0);
    assert_eq!(label(&app, cx, "strip"), "", "nothing to undo");
    // The next card is where this press was: the second half of it answers nothing.
    assert!(cx.update(|cx| held::settling(cx)));
    wait(cx, 550);
    assert!(!cx.update(|cx| held::settling(cx)));
    // The daemon still has the ask open long after: it was not settled, so it counts again.
    assert_eq!(waiting(&app, cx), 0);
    wait(cx, 5100);
    assert_eq!(waiting(&app, cx), 1);
}

/// A refused answer says why, and its card is there to be answered again.
#[gpui_kit::test]
fn a_refused_answer_brings_the_card_back(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|_, _| Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone")));
        });
    });
    allow(&app, cx);
    assert_eq!(waiting(&app, cx), 1);
    assert_ne!(label(&app, cx, "strip-words"), "");
    let back = cx.update(|cx| held::answers(cx).read(cx).back.clone());
    assert_eq!(back.expect("back").0.ask_id, "a_1");
    // Answered again, and it went through: what went wrong is over.
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|_, _| Ok(serde_json::json!({}))));
    });
    allow(&app, cx);
    assert_eq!(label(&app, cx, "strip-words"), "");
}

/// Two windows on one daemon, or `capi ask answer`: the ask closes just before the answer arrives.
/// The daemon refuses it, before or after the news of the closed ask gets here.
#[gpui_kit::test]
fn an_answer_to_a_card_closed_elsewhere_says_so(cx: &mut TestAppContext) {
    let app = open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(|_, _| {
                Err(CaptainError::new(
                    ErrorCode::Conflict,
                    "ask a_1 is already answered",
                ))
            });
        });
    });
    allow(&app, cx);
    let said = label(&app, cx, "strip-words");
    assert!(said.contains("别处"), "{said}");
}
