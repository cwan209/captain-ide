//! Headless tests of 引用 in Captain's chat: the quote above the input box, what is sent, and how
//! it comes back with a message that is taken back.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::model::Run;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

/// The chat with one message each way, Captain working on something.
fn open(cx: &mut TestAppContext) -> support::TestApp {
    let app = support::open(cx, support::sample());
    let row = |kind: &str, body: &str| -> Value {
        json!({"id": format!("m_{kind}"), "runId": "r_1", "turnId": "t_1", "origin": "user",
            "kind": kind, "body": body, "ok": null, "createdAt": "2026-12-22T00:00:00Z"})
    };
    let page = json!({"nextCursor": null, "items": [
        row("user_text", "进度怎么样"),
        row("assistant_text", "两个任务：\n\n- 登录\n- 测试"),
    ]});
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
            d.runs.insert(
                "r_cap".into(),
                Run {
                    id: "r_cap".into(),
                    role: "captain".into(),
                    state: "running".into(),
                    agent_status: Some("working".into()),
                    ..Run::default()
                },
            );
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app
}

fn click(app: &support::TestApp, id: &'static str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.click(id, cx));
    cx.run_until_parked();
}

fn enter(app: &support::TestApp, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
}

/// The text of every message sent, however it goes to Captain.
fn sent(app: &support::TestApp, cx: &mut TestAppContext) -> Vec<String> {
    app.calls(cx)
        .iter()
        .filter(|c| !matches!(c.method.as_str(), "captain.history" | "captain.recall"))
        .filter_map(|c| c.params["text"].as_str().map(str::to_owned))
        .collect()
}

const QUOTED: &str = "> Captain: 两个任务： 登录 测试\n\n先做登录";

#[gpui_kit::test]
fn a_quoted_message_goes_on_top_of_the_reply(cx: &mut TestAppContext) {
    let app = open(cx);
    click(&app, "captain-quote-1", cx);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-quoted").label(),
            Some("引用 Captain: 两个任务： 登录 测试")
        );
    });
    // Nothing but a quote is nothing to send.
    enter(&app, cx);
    assert!(sent(&app, cx).is_empty());
    // The click left the cursor in the box.
    app.window(cx, |w, cx| w.input("先做登录", cx));
    enter(&app, cx);
    assert_eq!(sent(&app, cx), [QUOTED]);
    app.window(cx, |w, _| assert!(w.try_find("captain-quoted").is_none()));
}

#[gpui_kit::test]
fn a_quote_can_be_dropped_or_replaced(cx: &mut TestAppContext) {
    let app = open(cx);
    click(&app, "captain-quote-1", cx);
    click(&app, "captain-quote-0", cx);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-quoted").label(),
            Some("引用 我: 进度怎么样")
        );
    });
    click(&app, "captain-quoted-remove", cx);
    click(&app, "captain-input", cx);
    app.window(cx, |w, cx| w.input("你好", cx));
    enter(&app, cx);
    assert_eq!(sent(&app, cx), ["你好"]);
}

#[gpui_kit::test]
fn a_message_taken_back_brings_its_quote(cx: &mut TestAppContext) {
    let app = open(cx);
    click(&app, "captain-quote-1", cx);
    app.window(cx, |w, cx| w.input("先做登录", cx));
    enter(&app, cx);
    click(&app, "captain-recall", cx);
    let calls = app.calls(cx);
    let back = calls.iter().rfind(|c| c.method == "captain.recall");
    assert_eq!(back.expect("a call").params["text"], QUOTED);
    app.window(cx, |w, _| assert!(w.try_find("captain-quoted").is_some()));
    enter(&app, cx);
    assert_eq!(sent(&app, cx), [QUOTED, QUOTED]);
}

#[gpui_kit::test]
fn a_message_taken_back_leaves_a_newer_quote_alone(cx: &mut TestAppContext) {
    let app = open(cx);
    click(&app, "captain-quote-1", cx);
    app.window(cx, |w, cx| w.input("先做登录", cx));
    enter(&app, cx);
    click(&app, "captain-quote-0", cx);
    click(&app, "captain-recall", cx);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("captain-quoted").label(),
            Some("引用 我: 进度怎么样")
        );
    });
    enter(&app, cx);
    // Neither quote is lost.
    let last = sent(&app, cx).pop();
    assert_eq!(last, Some(format!("> 我: 进度怎么样\n\n{QUOTED}")));
}
