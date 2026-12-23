//! Headless tests of 👍 and 👀 in Captain's chat: what a click sends, where the marks show and
//! how a thumbs-up is taken back. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::FakeCall;
use captain_desktop::store::model::{Node, Run};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

const THUMB: &str = "> Captain: 要我现在开始吗？\n\n👍";

/// Sent after the panel opened, whatever the clock says.
const NOW: &str = "2099-01-01T00:00:00Z";

fn row(turn: &str, kind: &str, body: &str) -> Value {
    row_at(NOW, turn, kind, body)
}

fn row_at(at: &str, turn: &str, kind: &str, body: &str) -> Value {
    json!({"id": format!("m_{turn}_{kind}"), "runId": "r_1", "turnId": turn, "origin": "user",
        "kind": kind, "body": body, "ok": null, "createdAt": at})
}

/// The conversation is `rows` from the `bump`th read on.
fn history(
    cx: &mut TestAppContext,
    app: &support::TestApp,
    rows: &[Value],
    bump: u64,
    status: &str,
) {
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
                    agent_status: Some(status.into()),
                    ..Run::default()
                },
            );
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
}

fn has(app: &support::TestApp, id: &'static str, cx: &mut TestAppContext) -> bool {
    app.window(cx, |w, _| w.try_find(id).is_some())
}

fn click(app: &support::TestApp, id: &'static str, cx: &mut TestAppContext) {
    app.window(cx, |w, cx| w.click(id, cx));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_thumb_is_sent_and_shows_on_the_message_until_taken_back(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "修一下登录"),
        row("t_1", "assistant_text", "要我现在开始吗？"),
    ];
    history(cx, &app, &rows, 1, "done");
    click(&app, "captain-thumb-1", cx);
    let sent = |app: &support::TestApp, cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        let to = |c: &&FakeCall| c.params["text"] == THUMB && c.method != "captain.recall";
        calls.iter().filter(to).count()
    };
    assert_eq!(sent(&app, cx), 1);
    // On the message at once, and no message of its own, before and after the history has it.
    assert!(has(&app, "captain-thumbed-1", cx));
    assert!(!has(&app, "captain-msg-2", cx));
    rows.push(row("t_2", "user_text", THUMB));
    rows.push(row("t_2", "assistant_text", "👍"));
    history(cx, &app, &rows, 2, "done");
    assert!(has(&app, "captain-thumbed-1", cx));
    assert!(!has(&app, "captain-msg-2", cx));
    // Again: taken back, and the box stays empty.
    click(&app, "captain-thumbed-1", cx);
    let calls = app.calls(cx);
    let back = calls.iter().rfind(|c| c.method == "captain.recall");
    assert_eq!(back.expect("a call").params["text"], THUMB);
    assert!(!has(&app, "captain-quoted", cx));
    assert_eq!(sent(&app, cx), 1);
    rows.truncate(2);
    history(cx, &app, &rows, 3, "done");
    assert!(has(&app, "captain-thumb-1", cx));
}

#[gpui_kit::test]
fn captain_marks_the_persons_message(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![row("t_1", "user_text", "以后都用中文")];
    history(cx, &app, &rows, 1, "working");
    assert!(has(&app, "captain-seen-0", cx));
    rows.push(row("t_1", "assistant_text", "👍"));
    history(cx, &app, &rows, 2, "done");
    assert!(!has(&app, "captain-seen-0", cx));
    assert!(has(&app, "captain-liked-0", cx));
    assert!(!has(&app, "captain-msg-1", cx));
}

#[gpui_kit::test]
fn the_eyes_go_once_captain_answers_in_words(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![row("t_1", "user_text", "有几个任务？")];
    history(cx, &app, &rows, 1, "working");
    assert!(has(&app, "captain-seen-0", cx));
    let place = |cx: &mut TestAppContext| app.window(cx, |w, _| w.find("captain-time-0").bounds());
    let marked = place(cx);
    rows.push(row("t_1", "assistant_text", "三个。"));
    history(cx, &app, &rows, 2, "done");
    assert!(!has(&app, "captain-seen-0", cx));
    assert_eq!(place(cx).size, marked.size);
}

#[gpui_kit::test]
fn eyes_that_are_the_whole_reply_stay(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![row("t_1", "user_text", "我下午不在")];
    history(cx, &app, &rows, 1, "working");
    rows.push(row("t_1", "assistant_text", "👀"));
    history(cx, &app, &rows, 2, "done");
    assert!(has(&app, "captain-seen-0", cx));
    assert!(!has(&app, "captain-msg-1", cx));
}

#[gpui_kit::test]
fn a_message_cut_off_by_a_restart_keeps_its_eyes(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "查一下磁盘"),
        row("t_1", "tool_call", "df -h"),
    ];
    history(cx, &app, &rows, 1, "done");
    assert!(has(&app, "captain-seen-0", cx));
    rows.push(row("t_1", "assistant_text", "还剩 50 GB。"));
    history(cx, &app, &rows, 2, "done");
    assert!(!has(&app, "captain-seen-0", cx));
}

#[gpui_kit::test]
fn a_captain_that_does_nothing_has_seen_nothing(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    history(cx, &app, &[row("t_1", "user_text", "在吗")], 1, "done");
    assert!(!has(&app, "captain-seen-0", cx));
}

#[gpui_kit::test]
fn a_message_taken_into_the_answer_before_it_loses_its_eyes(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let old = "2026-12-01T00:00:00Z";
    let mut rows = vec![
        row_at(old, "t_1", "user_text", "列一下任务"),
        row_at(old, "t_2", "user_text", "按时间排"),
        row_at(old, "t_1", "assistant_text", "都在这里。"),
    ];
    history(cx, &app, &rows, 1, "working");
    assert!(!has(&app, "captain-seen-0", cx) && has(&app, "captain-seen-1", cx));
    history(cx, &app, &rows, 2, "done");
    assert!(!has(&app, "captain-seen-1", cx));
    std::thread::sleep(std::time::Duration::from_millis(1100));
    rows.push(row("t_3", "user_text", "谁在跑？"));
    history(cx, &app, &rows, 3, "working");
    assert!(!has(&app, "captain-seen-1", cx));
    assert!(has(&app, "captain-seen-3", cx));
}

#[gpui_kit::test]
fn a_thumbs_down_and_a_question_mark_go_on_captains_message(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "修一下登录"),
        row("t_1", "assistant_text", "要我现在开始吗？"),
    ];
    history(cx, &app, &rows, 1, "done");
    let said = |mark: &str| format!("> Captain: 要我现在开始吗？\n\n{mark}");
    for (id, given, mark) in [
        ("captain-down-1", "captain-downed-1", "👎"),
        ("captain-unclear-1", "captain-uncleared-1", "❓"),
    ] {
        click(&app, id, cx);
        let calls = app.calls(cx);
        assert!(calls.iter().any(|c| c.params["text"] == said(mark)));
        assert!(has(&app, given, cx), "{mark}");
        assert!(!has(&app, "captain-msg-2", cx));
    }
    // Captain's words to it follow, and both marks stay on their message.
    rows.push(row("t_2", "user_text", &said("👎")));
    rows.push(row("t_2", "assistant_text", "哪里不对？"));
    rows.push(row("t_3", "user_text", &said("❓")));
    history(cx, &app, &rows, 2, "done");
    assert!(has(&app, "captain-downed-1", cx) && has(&app, "captain-uncleared-1", cx));
    assert!(has(&app, "captain-thumb-1", cx) && has(&app, "captain-msg-2", cx));
    assert!(!has(&app, "captain-msg-3", cx));
}

#[gpui_kit::test]
fn a_message_is_done_once_its_task_is(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let rows = [
        row("t_1", "user_text", "修一下登录"),
        row("t_1", "event", "task t_login created"),
        row("t_1", "assistant_text", "开了一个任务。"),
    ];
    let task = |intent: &str, cx: &mut TestAppContext| {
        cx.update(|cx| {
            app.store.update(cx, |s, cx| {
                let mut d = s.data().clone();
                d.nodes.retain(|n| n.id != "t_login");
                d.nodes.push(Node {
                    id: "t_login".into(),
                    intent: intent.into(),
                    ..Node::default()
                });
                s.set_data(d, cx);
            });
        });
        cx.run_until_parked();
    };
    task("todo", cx);
    history(cx, &app, &rows, 1, "done");
    assert!(!has(&app, "captain-seen-0", cx) && !has(&app, "captain-done-0", cx));
    task("done", cx);
    assert!(has(&app, "captain-done-0", cx) && !has(&app, "captain-seen-0", cx));
    // Opened again: not done any more.
    task("todo", cx);
    assert!(!has(&app, "captain-done-0", cx));
}

/// The second click hit the mark that had moved under the pointer: 👎 went out with 👍 (12/23).
#[gpui_kit::test]
fn a_double_click_gives_one_mark(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let rows = [
        row("t_1", "user_text", "修一下登录"),
        row("t_1", "assistant_text", "要我现在开始吗？"),
    ];
    history(cx, &app, &rows, 1, "done");
    let before = app.calls(cx).len();
    app.window(cx, |w, cx| w.double_click("captain-down-1", cx));
    cx.run_until_parked();
    let calls = app.calls(cx).split_off(before);
    let texts: Vec<_> = calls
        .iter()
        .filter_map(|c| c.params["text"].as_str())
        .collect();
    assert_eq!(texts, ["> Captain: 要我现在开始吗？\n\n👎"]);
}

/// Captain often answers the same words twice: the mark went to the newer one.
#[gpui_kit::test]
fn a_mark_stays_on_the_older_of_two_equal_answers(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row("t_1", "user_text", "先修登录"),
        row("t_1", "assistant_text", "好的。"),
        row("t_2", "user_text", "再修注册"),
        row("t_2", "assistant_text", "好的。"),
    ];
    history(cx, &app, &rows, 1, "done");
    click(&app, "captain-down-1", cx);
    let older = "> Captain: 好的。 (number 2 from the end)\n\n👎";
    assert_eq!(app.calls(cx).last().unwrap().params["text"], older);
    assert!(has(&app, "captain-downed-1", cx) && !has(&app, "captain-downed-3", cx));
    // Also once it is in the history and the same words came again.
    rows.push(row("t_3", "user_text", older));
    rows.push(row("t_3", "assistant_text", "好的。"));
    history(cx, &app, &rows, 2, "done");
    assert!(has(&app, "captain-downed-1", cx) && !has(&app, "captain-downed-3", cx));
    // Taken back by the words it was sent with.
    click(&app, "captain-downed-1", cx);
    let calls = app.calls(cx);
    let back = calls.iter().rfind(|c| c.method == "captain.recall");
    assert_eq!(back.unwrap().params["text"], older);
}
