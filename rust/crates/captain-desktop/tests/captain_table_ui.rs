//! Headless test of a table in Captain's answer: its bubble is as wide as the chat allows.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn answer(turn: &str, body: &str) -> Value {
    json!({"id": format!("m_{turn}"), "runId": "r_1", "turnId": turn, "origin": "user",
        "kind": "assistant_text", "body": body, "ok": null, "createdAt": "2099-01-01T00:00:00Z"})
}

#[gpui_kit::test]
fn a_table_with_few_words_around_it_gets_the_whole_width(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let table = "| Task | State | Next |\n| --- | --- | --- |\n\
        | Add export button | in review | you approve |\n| Fix login retry | running | wait |";
    let long =
        "The export button is in review and waits for you, the login retry still runs. ".repeat(4);
    let page = json!({"nextCursor": null, "items": [
        answer("t_1", &format!("Two tasks:\n\n{table}")),
        answer("t_2", &long),
        answer("t_3", "Two\nlines"),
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
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        let width = |id: &'static str| w.find(id).bounds().size.width;
        assert_eq!(width("captain-words-0"), width("captain-words-1"));
        // Short lines without a table still get a small bubble.
        assert!(width("captain-words-2") < width("captain-words-0") / 2.);
    });
}
