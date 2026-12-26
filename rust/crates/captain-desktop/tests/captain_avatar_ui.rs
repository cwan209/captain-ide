//! Headless test of the avatars in Captain's chat: one beside each run of messages, on the
//! sender's side. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::store::model::Run;
use captain_desktop::ui::text_size;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Pixels, TestAppContext, px};
use serde_json::{Value, json};

fn row(turn: &str, kind: &str, body: &str) -> Value {
    json!({"id": format!("m_{turn}_{kind}"), "runId": "r_1", "turnId": turn, "origin": "user",
        "kind": kind, "body": body, "ok": null, "createdAt": "2099-01-01T00:00:00Z"})
}

/// Captain (`status`) with this conversation.
fn chat(cx: &mut TestAppContext, app: &support::TestApp, rows: &[Value], bump: u64, status: &str) {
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

#[gpui_kit::test]
fn each_run_of_messages_has_its_senders_avatar_at_its_side(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let mut rows = vec![
        row(
            "t_1",
            "user_text",
            "修一下登录，再把失败的重试补上，然后写测试",
        ),
        row(
            "t_1",
            "assistant_text",
            "好的。我先看一下现在的登录流程是怎么写的。",
        ),
        row(
            "t_2",
            "assistant_text",
            "看完了，要改三个地方，改完再补测试。",
        ),
    ];
    chat(cx, &app, &rows, 1, "done");
    app.window(cx, |w, _| {
        let of = |id: &'static str| w.find(id).bounds();
        let (mine, captains) = (of("captain-avatar-0"), of("captain-avatar-1"));
        assert_eq!(w.find("captain-avatar-0").label(), Some("你"));
        assert_eq!(w.find("captain-avatar-1").label(), Some("Quoll"));
        // Two messages of Captain's in a row share one.
        assert!(w.try_find("captain-avatar-2").is_none());

        // Beside the first message of its run, never over it: mine right, Captain's left.
        assert!(mine.left() >= of("captain-msg-0").right());
        assert_eq!(mine.top(), of("captain-msg-0").top());
        assert!(captains.right() <= of("captain-msg-1").left());
        assert_eq!(captains.top(), of("captain-msg-1").top());
        // The second message lines up under the first, not under the avatar.
        assert_eq!(of("captain-msg-2").left(), of("captain-msg-1").left());
        // Both stay inside the panel.
        let panel = of("captain-chat");
        assert!(captains.left() >= panel.left() && mine.right() <= panel.right());
    });

    // Working on an answer to a new message: its empty bubble is Captain's too.
    rows.push(row("t_3", "user_text", "行"));
    chat(cx, &app, &rows, 2, "working");
    app.window(cx, |w, _| {
        assert_eq!(w.find("captain-avatar-3").label(), Some("Quoll"));
        let bubble = w.find("captain-thinking").bounds();
        assert_eq!(w.find("captain-avatar-3").bounds().top(), bubble.top());
    });

    // Going on after words of its own: the face that shows it thinks is there again, in line and
    // close to the message above.
    rows.push(row("t_3", "assistant_text", "先看日志。"));
    chat(cx, &app, &rows, 3, "working");
    app.window(cx, |w, _| {
        let (said, thinks) = (w.find("captain-msg-4"), w.find("captain-thinking"));
        assert_eq!(thinks.bounds().left(), said.bounds().left());
        let face = w.find("captain-avatar-4").bounds();
        assert_eq!(face.top(), thinks.bounds().top());
        assert_eq!(
            face.left(),
            w.find("captain-avatar-3").bounds().left(),
            "both faces stand in one column"
        );
    });

    // An agent's report: Quoll is at work, but the person waits for nothing (Luke 12/25).
    let mut news = row("t_4", "user_text", "[done] tests pass");
    news["origin"] = json!("agent");
    rows.push(news);
    chat(cx, &app, &rows, 4, "working");
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-thinking").is_none());
        assert!(w.try_find("captain-avatar-4").is_none());
    });
    // They write in the middle of that: now they do.
    rows.push(row("t_5", "user_text", "还要多久？"));
    chat(cx, &app, &rows, 5, "working");
    app.window(cx, |w, _| {
        assert!(w.try_find("captain-thinking").is_some());
    });
}

/// Luke 12/25: "头像不够大，没有和聊天框 align". His text was larger, the face was not.
#[gpui_kit::test]
fn a_face_is_as_tall_as_a_bubble_of_one_line_at_every_text_size(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let rows = [
        row("t_1", "user_text", "在吗"),
        row("t_1", "assistant_text", "在。"),
        row("t_2", "user_text", "行"),
    ];
    chat(cx, &app, &rows, 1, "working");
    for percent in [80, 100, 140] {
        cx.update(|cx| text_size::set(percent, cx));
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let same = |a: Pixels, b: Pixels, what: &str| {
                assert!((a - b).abs() <= px(1.), "{percent} % {what}: {a} and {b}");
            };
            for (face, words) in [
                ("captain-avatar-0", "captain-words-0"),
                ("captain-avatar-1", "captain-words-1"),
            ] {
                let (face, words) = (w.find(face).bounds(), w.find(words).bounds());
                same(face.center().y, words.center().y, "middle");
            }
            let face = w.find("captain-avatar-3").bounds();
            let bubble = w.find("captain-thinking").bounds();
            same(face.top(), bubble.top(), "top");
            same(face.bottom(), bubble.bottom(), "bottom");
        });
    }
}
