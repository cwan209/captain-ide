//! Headless tests of the strip with 撤销 (`app::strip`): what is held goes out exactly once, or
//! never when it is taken back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use captain_desktop::app::routes::Route;
use captain_desktop::app::strip;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App, Task, TestAppContext};

type Log = Rc<RefCell<Vec<String>>>;

/// Holds an act called `name`, noting in `log` when it goes out or is taken back.
fn hold(name: &'static str, log: &Log, cx: &mut App) {
    let (sent, undone) = (log.clone(), log.clone());
    strip::hold(
        format!("已选「{name}」"),
        move |_| {
            sent.borrow_mut().push(format!("send {name}"));
            Task::ready(())
        },
        move |_| undone.borrow_mut().push(format!("undo {name}")),
        cx,
    );
}

fn wait(cx: &mut TestAppContext, ms: u64) {
    // In steps: the strip's timer starts again after each of its own.
    for _ in 0..ms / 50 {
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }
}

fn label(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
    app.window(cx, |w, _| {
        w.try_find(id)
            .and_then(|f| f.label().map(ToOwned::to_owned))
    })
}

#[gpui_kit::test]
fn a_held_act_goes_out_once_its_time_is_up(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let log = Log::default();
    cx.update(|cx| hold("允许", &log, cx));
    assert_eq!(label(&app, cx, "strip").as_deref(), Some("已选「允许」"));
    // Another page keeps it.
    app.go(cx, Route::Settings);
    wait(cx, 2900);
    assert!(log.borrow().is_empty());
    assert!(label(&app, cx, "strip").is_some());
    wait(cx, 200);
    assert_eq!(*log.borrow(), ["send 允许"]);
    assert!(label(&app, cx, "strip").is_none());
    wait(cx, 5000);
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn undo_means_it_never_happened(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let log = Log::default();
    cx.update(|cx| hold("允许", &log, cx));
    wait(cx, 1000);
    app.window(cx, |w, cx| w.click("strip-undo", cx));
    assert!(label(&app, cx, "strip").is_none());
    wait(cx, 5000);
    assert_eq!(*log.borrow(), ["undo 允许"]);
}

#[gpui_kit::test]
fn the_next_act_sends_the_one_before_and_has_its_own_time(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let log = Log::default();
    cx.update(|cx| hold("a", &log, cx));
    wait(cx, 2000);
    cx.update(|cx| hold("b", &log, cx));
    assert_eq!(*log.borrow(), ["send a"]);
    // The first one's timer must not cut the second one short.
    wait(cx, 2000);
    assert_eq!(log.borrow().len(), 1);
    assert_eq!(label(&app, cx, "strip").as_deref(), Some("已选「b」"));
    wait(cx, 1100);
    assert_eq!(*log.borrow(), ["send a", "send b"]);
}

#[gpui_kit::test]
fn quitting_sends_what_is_held(cx: &mut TestAppContext) {
    let _app = support::open(cx, support::sample());
    let log = Log::default();
    cx.update(|cx| hold("允许", &log, cx));
    cx.quit();
    assert_eq!(*log.borrow(), ["send 允许"]);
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
    let log = Log::default();
    cx.update(|cx| {
        hold("允许", &log, cx);
        strip::failed("没送出：没连上", cx);
    });
    assert!(log.borrow().is_empty(), "words must not send what is held");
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
