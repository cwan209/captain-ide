//! Headless tests of `@` in Captain's input box: the list, its keys, what is sent, and that
//! ordinary text with an `@` is left alone.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::live::Dirty;
use captain_desktop::views::captain::picker::Picker;
use captain_protocol::{CaptainError, ErrorCode};
use gpui_kit::component::input::TextareaState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, EntityInputHandler as _, TestAppContext};
use serde_json::json;

const PR: &str = "https://github.com/o/r/pull/12";

/// The sample tree and one pull request; sending fails when `offline`.
fn open(cx: &mut TestAppContext, offline: bool) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, _| match m {
                "artifact.list" => Ok(json!({"items": [{"taskId": "t_a", "kind": "pr", "ref": PR,
                    "title": "feat: retry", "createdAt": "2026-12-22T00:00:00Z"}]})),
                "captain.send" if offline => Err(CaptainError::new(ErrorCode::Internal, "no")),
                _ => Ok(json!({})),
            });
        });
    });
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app
}

fn typed(app: &support::TestApp, text: &str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.input(text, cx));
    cx.run_until_parked();
}

fn press(app: &support::TestApp, key: &str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.press(key, cx));
    cx.run_until_parked();
}

fn list(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.window(cx, |w, _| {
        (0..)
            .map_while(|i| w.try_find(format!("captain-at-{i}")))
            .map(|e| e.label().unwrap().to_owned())
            .collect()
    })
}

fn sent(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.calls(cx)
        .iter()
        .filter(|c| c.method == "captain.send")
        .map(|c| c.params["text"].as_str().unwrap().to_owned())
        .collect()
}

#[gpui_kit::test]
fn a_task_and_a_pull_request_are_named_by_link(cx: &mut TestAppContext) {
    let app = open(cx, false);
    typed(&app, "先做@测试", cx);
    assert_eq!(list(&app, cx), ["还没开始 写测试"]);
    press(&app, "enter", cx);
    assert!(sent(&app, cx).is_empty(), "Enter picked, it did not send");
    typed(&app, "再看 @12", cx);
    assert_eq!(list(&app, cx), ["PR #12 feat: retry"]);
    app.window(cx, |w, cx| w.click("captain-at-0", cx));
    cx.run_until_parked();
    press(&app, "enter", cx);
    let text = format!("先做[写测试](captain://task/t_b)再看 [#12 feat: retry]({PR} \"task t_a\")");
    assert_eq!(sent(&app, cx), [text]);
}

#[gpui_kit::test]
fn an_ordinary_at_never_holds_enter_back(cx: &mut TestAppContext) {
    let app = open(cx, false);
    for text in [
        "发给 luke@example.com",
        "装 @types/node",
        "@",
        "@测试 好了吗",
    ] {
        typed(&app, text, cx);
        press(&app, "enter", cx);
        assert_eq!(sent(&app, cx).last().map(String::as_str), Some(text));
    }
    // Esc: this `@` is text.
    typed(&app, "@测", cx);
    press(&app, "escape", cx);
    assert!(list(&app, cx).is_empty());
    typed(&app, "试", cx);
    assert!(list(&app, cx).is_empty());
    press(&app, "enter", cx);
    assert_eq!(sent(&app, cx).last().map(String::as_str), Some("@测试"));
}

#[gpui_kit::test]
fn the_arrows_walk_the_list(cx: &mut TestAppContext) {
    let app = open(cx, false);
    typed(&app, "@", cx);
    let rows = list(&app, cx);
    assert_eq!(rows.len(), 1, "only the main task: {rows:?}");
    assert!(rows[0].ends_with("重写登录流程"), "{rows:?}");
    // A subtask is there once its name is typed, after the main task.
    typed(&app, "写", cx);
    let rows = list(&app, cx);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[1].ends_with("写测试"), "{rows:?}");
    press(&app, "down", cx);
    press(&app, "down", cx);
    press(&app, "up", cx);
    press(&app, "enter", cx);
    assert!(sent(&app, cx).is_empty());
    press(&app, "enter", cx);
    let second = rows[1].split_once(' ').unwrap().1;
    assert!(sent(&app, cx)[0].starts_with(&format!("[{second}](")));
}

#[gpui_kit::test]
fn a_chip_goes_whole_and_comes_back_a_chip(cx: &mut TestAppContext) {
    let app = open(cx, true);
    typed(&app, "@测试", cx);
    press(&app, "tab", cx);
    // Not sent: the message is back in the box.
    press(&app, "enter", cx);
    // One Backspace for the whole chip.
    press(&app, "backspace", cx);
    typed(&app, "好", cx);
    press(&app, "enter", cx);
    assert_eq!(sent(&app, cx).last().map(String::as_str), Some("好"));
}

#[gpui_kit::test]
fn an_input_method_at_work_keeps_its_keys(cx: &mut TestAppContext) {
    let app = open(cx, false);
    let (input, picker) = app.window(cx, |w, cx| {
        let input = cx.new(|cx| TextareaState::new(w, cx));
        let picker = cx.new(|cx| Picker::new(app.store.clone(), input.clone(), cx));
        input.update(cx, |s, cx| s.insert("@", w, cx));
        (input, picker)
    });
    let is_open = |cx: &mut TestAppContext| cx.update(|cx| picker.read(cx).is_open());
    assert!(is_open(cx));
    // Composing: Enter and the arrows choose the candidate, not a row here.
    app.window(cx, |w, cx| {
        input.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "测试", None, w, cx);
        });
    });
    assert!(!is_open(cx));
    app.window(cx, |w, cx| {
        input.update(cx, |s, cx| s.replace_text_in_range(None, "测试", w, cx));
    });
    assert!(is_open(cx));
}

/// A pull request registered while the app runs comes as a `task` event of the type
/// `artifact.added`; waiting for an entity `artifact`, the app knew it only after a reconnect.
#[gpui_kit::test]
fn a_pull_request_opened_meanwhile_is_known(cx: &mut TestAppContext) {
    let app = open(cx, false);
    // The open tray reads the list too, for the pull requests that wait for a review.
    app.window(cx, |w, cx| w.click("tray-close", cx));
    app.window(cx, |w, cx| w.click("captain-input", cx));
    let tell = |cx: &mut TestAppContext, event: serde_json::Value| {
        let mut data = cx.update(|cx| app.store.read(cx).data().clone());
        Dirty::default().note(&event, &mut data);
        app.set_data(cx, data);
        cx.run_until_parked();
    };
    let reads = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        let all = calls.iter().filter(|c| c.method == "artifact.list").count();
        all - 1 // the tray's, before it was closed
    };
    tell(
        cx,
        json!({"entity": "captain", "type": "captain.message_added"}),
    );
    typed(&app, "@", cx);
    assert_eq!(reads(cx), 2, "the chat's links and the list");
    tell(cx, json!({"entity": "task", "type": "artifact.added"}));
    assert_eq!(reads(cx), 3, "the chat's links, with no news from Quoll");
    typed(&app, "1", cx);
    assert_eq!(reads(cx), 4, "the list");
    tell(cx, json!({"entity": "task", "type": "task.updated"}));
    typed(&app, "2", cx);
    assert_eq!(reads(cx), 4);
}
