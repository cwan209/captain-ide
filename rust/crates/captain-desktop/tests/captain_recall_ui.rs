//! Headless tests of 撤回 in Captain's chat: which message can be taken back, where the button is
//! and what comes back into the input box. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::model::Run;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn row(turn: &str, kind: &str, body: &str) -> Value {
    json!({"id": format!("m_{turn}_{kind}"), "runId": "r_1", "turnId": turn, "origin": "user",
        "kind": kind, "body": body, "ok": null, "createdAt": "2026-12-22T00:00:00Z"})
}

/// Captain works, and its conversation is `rows` from the `bump`th read on.
fn history(cx: &mut TestAppContext, app: &support::TestApp, rows: &[Value], bump: u64) {
    let page = json!({"nextCursor": null, "items": rows});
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
            d.bumps.insert("captain".into(), bump);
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
}

#[gpui_kit::test]
fn a_message_goes_back_into_the_box_and_shows_once_when_sent_again(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "你好"),
        row("t_1", "assistant_text", "你好！"),
    ];
    history(cx, &app, &rows, 1);
    // Answered: nothing to take back.
    app.window(cx, |w, _| assert!(w.try_find("captain-recall").is_none()));
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.input("再说一句", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    app.window(cx, |w, cx| w.click("captain-recall", cx));
    cx.run_until_parked();
    let calls = app.calls(cx);
    let last = calls.iter().rfind(|c| c.method == "captain.recall");
    assert_eq!(last.expect("a call").params["text"], "再说一句");
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-msg-2").is_none());
        assert!(w.try_find("captain-recall").is_none());
    });
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    // The history gives it a turn the panel did not know: still shown once.
    rows.push(row("t_2", "user_text", "再说一句"));
    history(cx, &app, &rows, 2);
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-msg-2").label(), Some("你：再说一句"));
        assert!(w.try_find("captain-msg-3").is_none());
    });
}

#[gpui_kit::test]
fn a_waiting_message_keeps_its_button_in_sight_and_its_lines(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let rows = [
        row("t_1", "user_text", "先做这个"),
        row("t_2", "user_text", "第一行\n第二行"),
        row("t_1", "assistant_text", "做完了。"),
    ];
    history(cx, &app, &rows, 1);
    // Below the answer to the message before it, not above, where a long answer hides it.
    app.window(cx, |w, _| {
        let button = w.find("captain-recall").bounds();
        let answer = w.find("captain-msg-2").bounds();
        assert!(button.origin.y >= answer.origin.y + answer.size.height);
    });
    app.window(cx, |w, cx| w.click("captain-recall", cx));
    cx.run_until_parked();
    // The cursor is after the text, and Shift+Enter starts a line instead of sending.
    app.window(cx, |w, cx| w.press("shift-enter", cx));
    app.window(cx, |w, cx| w.input("第三行", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    let calls = app.calls(cx);
    let sent = calls.iter().rfind(|c| {
        c.params["text"]
            .as_str()
            .is_some_and(|t| t.ends_with("第三行"))
    });
    assert_eq!(
        sent.expect("a call").params["text"],
        "第一行\n第二行\n第三行"
    );
}

#[gpui_kit::test]
fn every_message_sent_while_captain_is_held_up_shows(cx: &mut TestAppContext) {
    // A dialog in the terminal keeps them out of the history until it is closed.
    let app = support::open(cx, support::sample());
    let mut rows = vec![row("t_1", "user_text", "你好")];
    history(cx, &app, &rows, 1);
    app.window(cx, |w, cx| w.click("captain-input", cx));
    for text in ["一", "二", "三"] {
        app.window(cx, |w, cx| w.input(text, cx));
        app.window(cx, |w, cx| w.press("enter", cx));
        cx.run_until_parked();
    }
    let shown = |cx: &mut TestAppContext| -> Vec<String> {
        app.window(cx, |w, _| {
            (0..)
                .map_while(|i| w.try_find(format!("captain-msg-{i}")))
                .map(|e| e.label().unwrap_or_default().to_owned())
                .collect()
        })
    };
    let all = ["你：你好", "你：一", "你：二", "你：三"];
    assert_eq!(shown(cx), all);
    // The first ones arrive: each shows once, in its place.
    rows.push(row("t_2", "user_text", "一"));
    rows.push(row("t_3", "user_text", "二"));
    history(cx, &app, &rows, 2);
    assert_eq!(shown(cx), all);
    // The newest is the one to take back.
    app.window(cx, |w, cx| w.click("captain-recall", cx));
    cx.run_until_parked();
    assert_eq!(shown(cx), all[..3]);
}

#[gpui_kit::test]
fn a_message_on_its_way_is_not_taken_for_an_older_one_with_its_words(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "你好"),
        row("t_2", "user_text", "可以"),
        row("t_2", "assistant_text", "开始了"),
    ];
    history(cx, &app, &rows, 1);
    app.window(cx, |w, cx| w.click("captain-input", cx));
    app.window(cx, |w, cx| w.input("可以", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    // The oldest row left the page, so every message moved up by one.
    rows.remove(0);
    history(cx, &app, &rows, 2);
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-msg-0").label(), Some("你：可以"));
        assert_eq!(w.find("captain-msg-2").label(), Some("你：可以"));
    });
}

/// The message before it has the button by the second click, and Captain may be at work on that
/// one: it was stopped (12/23).
#[gpui_kit::test]
fn a_double_click_takes_back_one_message(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let rows = [
        row("t_1", "user_text", "先做这个"),
        row("t_2", "user_text", "再做那个"),
    ];
    history(cx, &app, &rows, 1);
    app.window(cx, |w, cx| w.double_click("captain-recall", cx));
    cx.run_until_parked();
    let calls = app.calls(cx);
    let back = calls.iter().filter(|c| c.method == "captain.recall");
    let texts: Vec<_> = back.filter_map(|c| c.params["text"].as_str()).collect();
    assert_eq!(texts, ["再做那个"]);
}

/// Two messages waited for a daemon that hung, and came back in reverse order (real Claude, 12/24).
#[gpui_kit::test]
fn messages_that_were_not_sent_come_back_in_their_order(cx: &mut TestAppContext) {
    use captain_protocol::{CaptainError, ErrorCode};
    use gpui_kit::AppContext as _;
    let app = support::open(cx, support::sample());
    history(cx, &app, &[], 1);
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            let mut tries = 0;
            s.answer_with(move |_, _| {
                tries += 1;
                if tries <= 2 {
                    return Err(CaptainError::new(ErrorCode::DaemonUnavailable, "gone"));
                }
                Ok(json!({}))
            });
        });
    });
    // Both are on their way before either fails.
    app.window(cx, |w, cx| w.click("captain-input", cx));
    for text in ["一", "二"] {
        cx.update_window(app.handle.into(), |_, w, cx| w.input(text, cx))
            .unwrap();
        cx.update_window(app.handle.into(), |_, w, cx| w.press("enter", cx))
            .unwrap();
    }
    cx.run_until_parked();
    app.window(cx, |w, cx| w.press("enter", cx));
    cx.run_until_parked();
    let sent: Vec<_> = app
        .calls(cx)
        .into_iter()
        .filter_map(|c| c.params["text"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(sent, ["一", "二", "一 二"]);
}
