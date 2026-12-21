//! Headless test of ▶ on shell blocks in Captain's messages: a click opens the command's pane
//! under the conversation, closing it takes the pane away. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn a_shell_block_in_captains_answer_runs_on_play(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let answer = "跑一下：\n\n```bash\necho captain-run-ok\n```\n\n```rust\nfn main() {}\n```\n\n```sh\nexit 3\n```\n";
    let first = answer.find("```bash").unwrap();
    let second = answer.find("```sh").unwrap();
    let page = serde_json::json!({"nextCursor": null, "items": [
        {"id": "m_1", "runId": "r_1", "turnId": "t", "origin": "user", "kind": "assistant_text",
         "body": answer, "ok": null, "createdAt": "2026-12-20T00:00:00Z"},
    ]});
    cx.update(|cx| {
        app.store.update(cx, |s, cx| {
            s.answer_with(move |m, _| {
                Ok(if m == "captain.history" {
                    page.clone()
                } else {
                    serde_json::json!({})
                })
            });
            let mut d = s.data().clone();
            d.bumps.insert("captain".into(), 1);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    app.window(cx, |w, _| {
        // Only the shell block has the buttons; the Rust one stays gpui-kit's code block.
        assert_eq!(
            w.find(format!("run-block-{first}")).label(),
            Some("echo captain-run-ok")
        );
        assert_eq!(
            w.find(format!("run-block-{second}")).label(),
            Some("exit 3")
        );
        assert!(w.try_find("captain-run").is_none());
    });
    // Each block's ▶ runs its own command, the second as much as the first.
    for (at, cmd) in [(first, "echo captain-run-ok"), (second, "exit 3")] {
        app.window(cx, |w, cx| w.click(format!("run-block-{at}-run"), cx));
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let run = w.find("captain-run");
            let label = run.label().unwrap_or_default();
            assert!(label.starts_with(&format!("{cmd} · ")), "{label}");
        });
    }
    app.window(cx, |w, cx| w.click("captain-run-close", cx));
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("captain-run").is_none()));
}
