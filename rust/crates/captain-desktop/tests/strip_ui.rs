//! Headless tests of the strip (`app::strip`): 撤销 for a thing done, words, and calls at quit.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use captain_desktop::app::strip;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App, AppContext as _, TestAppContext};
use support::wait;

type Log = Rc<RefCell<Vec<String>>>;

fn label(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    app.window(cx, |w, _| {
        w.try_find(id)
            .and_then(|f| f.label().map(ToOwned::to_owned))
    })
}

#[gpui_kit::test]
fn quitting_waits_for_a_call_on_its_way(cx: &mut TestAppContext) {
    let _app = support::open(cx, support::sample());
    let sent = Arc::new(AtomicBool::new(false));
    cx.update(|cx| {
        let sent = sent.clone();
        let call = cx.background_spawn(async move { sent.store(true, Ordering::SeqCst) });
        strip::send(call, cx);
    });
    assert!(!sent.load(Ordering::SeqCst));
    cx.quit();
    assert!(sent.load(Ordering::SeqCst));
}

#[gpui_kit::test]
fn a_thing_done_can_be_undone_and_then_goes_by_itself(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let log = Log::default();
    let put = |log: &Log, cx: &mut App| {
        let log = log.clone();
        strip::done("已保存", move |_| log.borrow_mut().push("back".into()), cx);
    };
    cx.update(|cx| put(&log, cx));
    assert_eq!(label(&app, cx, "strip").as_deref(), Some("已保存"));
    app.window(cx, |w, cx| w.click("strip-undo", cx));
    assert_eq!(*log.borrow(), ["back"]);
    cx.update(|cx| put(&log, cx));
    wait(cx, 4100);
    assert!(label(&app, cx, "strip").is_none());
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn a_failure_stands_beside_undo_until_closed(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        strip::done("已保存", |_| {}, cx);
        strip::failed("没送出：没连上", cx);
    });
    assert!(label(&app, cx, "strip").is_some());
    wait(cx, 10_000);
    assert_eq!(
        label(&app, cx, "strip-words").as_deref(),
        Some("没送出：没连上")
    );
    app.window(cx, |w, cx| w.click("strip-close", cx));
    assert!(label(&app, cx, "strip-words").is_none());
    cx.update(|cx| strip::say("重新读过了", cx));
    assert!(label(&app, cx, "strip-words").is_some());
    wait(cx, 4100);
    assert!(label(&app, cx, "strip-words").is_none());
}

/// A failure lay on the open card's buttons until it was closed (Mac mini 12/23).
#[gpui_kit::test]
fn a_failure_is_beside_the_tray_not_on_it(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    cx.update(|cx| strip::failed("没送出：没连上", cx));
    app.window(cx, |w, _| {
        let (said, tray) = (
            w.find("strip-words").bounds(),
            w.find("tray-cards").bounds(),
        );
        assert!(said.right() <= tray.left(), "{said:?} {tray:?}");
        assert!(said.left() >= gpui_kit::px(0.));
    });
}

/// It covered the image button of Captain's box, cut off after three lines, until closed by hand
/// (real Claude, 12/23).
#[gpui_kit::test]
fn a_failure_is_whole_off_captains_box_and_goes_by_itself(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let bounds = |cx: &mut TestAppContext| app.window(cx, |w, _| w.find("strip-words").bounds());
    cx.update(|cx| strip::failed("没送出：没连上", cx));
    let short = bounds(cx).size.height;
    cx.update(|cx| strip::failed("批准没成功：这个计划还缺完成条件。".repeat(8), cx));
    wait(cx, 300);
    let said = bounds(cx);
    assert!(said.size.height > short * 2., "{said:?}");
    let image = app.window(cx, |w, _| w.find("captain-image").bounds());
    assert!(said.bottom() <= image.top(), "{said:?} {image:?}");
    // Behind other windows nobody has read it.
    wait(cx, 60_000);
    assert!(label(&app, cx, "strip-words").is_some());
    app.window(cx, |w, _| w.activate_window());
    wait(cx, 32_000);
    assert!(label(&app, cx, "strip-words").is_none());
}
