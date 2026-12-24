//! A failed push in the PR strip: the card's words and first button are there, and the card itself
//! is not under it a second time (Luke 12/24).
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::{Ask, Data};
use captain_desktop::views::asks::held;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::json;

fn data(why: &str) -> Data {
    Data {
        loose_asks: vec![Ask {
            id: "a_9".into(),
            task_id: Some("t_root".into()),
            kind: "event".into(),
            body: format!(
                "Task t_root \"重写登录流程\" passed verification. Could not push captain/t_root to origin: {why}"
            ),
            state: "open".into(),
            ..Ask::default()
        }],
        ..support::sample()
    }
}

const OFFLINE: &str = "fatal: unable to access 'https://github.com/acme/shop.git/': Could not resolve host: github.com";

fn open(cx: &mut TestAppContext, answers: bool) -> support::TestApp {
    open_with(cx, OFFLINE, answers)
}

fn open_with(cx: &mut TestAppContext, why: &'static str, answers: bool) -> support::TestApp {
    let app = support::open_wide(cx, data(why), 1280.);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |method, _| match method {
                "task.prs" => Ok(json!({"items": [], "failed": [{"taskId": "t_root",
                    "askId": "a_9", "step": "push", "branch": "captain/t_root",
                    "reason": why}]})),
                "ask.answer" if !answers => {
                    Err(CaptainError::new(ErrorCode::Internal, "the daemon is busy"))
                }
                _ => Ok(json!({"items": []})),
            });
        });
    });
    app.go(cx, Route::task("t_root"));
    app
}

fn label(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> String {
    app.window(cx, |w, _| {
        let found = w.try_find(id).and_then(|e| e.label().map(str::to_owned));
        found.unwrap_or_default()
    })
}

fn there(app: &support::TestApp, cx: &mut TestAppContext, id: &'static str) -> bool {
    app.window(cx, |w, _| w.try_find(id).is_some())
}

#[gpui_kit::test]
fn the_strip_says_it_once_and_tries_again(cx: &mut TestAppContext) {
    let app = open(cx, true);
    let said = label(&app, cx, "pr-row-0");
    assert!(
        said.starts_with("没推上去 · 重写登录流程 · 任务做完了，但代码没能推到 GitHub"),
        "{said}"
    );
    assert!(!said.contains("fatal"), "{said}");
    assert!(!there(&app, cx, "ask-a_9"), "said twice");
    app.window(cx, |w, cx| w.click("pr-again-0", cx));
    let sent = app.calls(cx);
    let sent = sent.iter().find(|c| c.method == "ask.answer");
    assert_eq!(sent.expect("an answer").params["id"], "a_9");
    let said = label(&app, cx, "pr-row-0");
    assert!(said.starts_with("正在再试 · 重写登录流程"), "{said}");
    assert!(!there(&app, cx, "pr-again-0"));
}

#[gpui_kit::test]
fn an_answer_that_fails_brings_the_buttons_back(cx: &mut TestAppContext) {
    let app = open(cx, false);
    app.window(cx, |w, cx| w.click("pr-again-0", cx));
    assert!(there(&app, cx, "pr-again-0"));
    assert_ne!(label(&app, cx, "strip-words"), "");
    assert!(!there(&app, cx, "ask-a_9"));
}

#[gpui_kit::test]
fn details_bring_the_card_and_leave_a_line(cx: &mut TestAppContext) {
    let app = open(cx, true);
    app.window(cx, |w, cx| w.click("tab-plan", cx));
    app.window(cx, |w, cx| w.click("pr-details-0", cx));
    let work = Route::Task {
        id: "t_root".into(),
        tab: TaskTab::Work,
    };
    assert_eq!(app.route(cx), work);
    assert!(there(&app, cx, "ask-a_9"));
    let said = label(&app, cx, "pr-row-0");
    assert_eq!(said, "没推上去 · 重写登录流程 · 连不上 GitHub · 等你处理");
}

#[gpui_kit::test]
fn telling_captain_opens_the_cards_box_with_the_keyboard_in_it(cx: &mut TestAppContext) {
    let app = open(cx, true);
    app.window(cx, |w, cx| w.click("pr-tell-0", cx));
    assert!(there(&app, cx, "ask-a_9-input"));
    app.window(cx, |w, cx| w.input("用另一个分支", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let sent = app.calls(cx);
    let sent = sent.iter().find(|c| c.method == "ask.answer");
    assert!(
        sent.expect("an answer")
            .params
            .to_string()
            .contains("用另一个分支")
    );
}

#[gpui_kit::test]
fn a_reason_the_card_folds_away_is_named_in_a_few_words(cx: &mut TestAppContext) {
    let why = "remote: Permission to acme/shop.git denied to luke.\nremote: See the access settings of this repository, or ask one of its owners\nTo https://github.com/acme/shop.git\n ! [remote rejected] captain/t_root -> captain/t_root (pre-receive hook declined)\nerror: failed to push some refs";
    let app = open_with(cx, why, true);
    let said = label(&app, cx, "pr-row-0");
    assert!(
        said.ends_with("Permission to acme/shop.git denied to luke."),
        "{said}"
    );
}

/// Pages stay alive once opened. Each strip wrote the one list of cards the strips have, and its
/// news made the other write again: the app hung at 100% CPU (Luke 12/24).
#[gpui_kit::test]
fn pages_opened_before_leave_the_strip_its_cards(cx: &mut TestAppContext) {
    let app = open(cx, true);
    app.go(cx, Route::task("t_b"));
    app.go(cx, Route::task("t_root"));
    assert!(there(&app, cx, "pr-again-0"));
    assert!(!there(&app, cx, "ask-a_9"), "said twice");
    app.window(cx, |w, cx| w.click("pr-details-0", cx));
    assert!(there(&app, cx, "ask-a_9"));
}

/// A page left while its strip had a card does not keep it from the other places that show it.
#[gpui_kit::test]
fn a_page_that_was_left_gives_its_cards_back(cx: &mut TestAppContext) {
    let app = open(cx, true);
    assert!(cx.update(|cx| held::is_in_strip("a_9", cx)));
    app.go(cx, Route::Home);
    assert!(!cx.update(|cx| held::is_in_strip("a_9", cx)));
}
