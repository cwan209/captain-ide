//! Headless test of ▶ on shell blocks in Captain's messages: a click opens the command's pane
//! under the conversation, closing it takes the pane away. Real frame, fake store.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::views::captain::run_block;
use gpui_kit::TestAppContext;
use gpui_kit::component::Theme;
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

/// Shows `answers` as Captain's in the chat.
fn say(cx: &mut TestAppContext, app: &support::TestApp, answers: &[&str]) {
    let items: Vec<_> = answers
        .iter()
        .enumerate()
        .map(|(i, body)| {
            let turn = format!("t{i}");
            serde_json::json!({"id": turn, "runId": "r_1", "turnId": turn, "origin": "user",
                "kind": "assistant_text", "body": body, "ok": null,
                "createdAt": "2026-12-20T00:00:00Z"})
        })
        .collect();
    let page = serde_json::json!({"nextCursor": null, "items": items});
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
            *d.bumps.entry("captain".into()).or_default() += 1;
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
}

/// A Mermaid flowchart in an answer is drawn whole, inside its bubble; a type the app cannot draw
/// shows its source.
#[gpui_kit::test]
fn a_mermaid_block_in_captains_answer_is_drawn(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let flow = "A request goes through three parts:\n\n```mermaid\nflowchart TD\na[Browser] --> b{Signed in?}\nb -->|yes| c[API]\nb -->|no| d[Login page]\nc --> e[(Database)]\n```\n\nThe API checks the session.";
    let at = flow.find("```mermaid").unwrap();
    let other = "```mermaid\nstateDiagram-v2\nIdle --> Busy\n```";
    say(cx, &app, &[flow, other]);
    app.window(cx, |w, _| {
        let bubble = w.find("captain-msg-0").bounds();
        let drawn = w.find("diagram-canvas").bounds();
        assert!(w.try_find(format!("diagram-{at}")).is_some());
        assert!(drawn.size.height > gpui_kit::px(150.), "{drawn:?}");
        assert!(
            bubble.top() < drawn.top() && drawn.bottom() < bubble.bottom(),
            "{drawn:?} in {bubble:?}"
        );
        let texts = gpui_kit::base::test_support::texts(w);
        assert!(!texts.iter().any(|t| t.text().contains("-->|yes|")));
        // A type it cannot draw shows its source.
        assert!(texts.iter().any(|t| t.text().contains("Idle --> Busy")));
    });
    // It follows the text size (⌘+), whole and inside the bubble still.
    let width = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let (bubble, drawn) = (
                w.find("captain-msg-0").bounds(),
                w.find("diagram-canvas").bounds(),
            );
            assert!(drawn.bottom() < bubble.bottom(), "{drawn:?} in {bubble:?}");
            f32::from(drawn.size.width)
        })
    };
    let normal = width(cx);
    cx.update(|cx| Theme::update(cx, |t| t.font_size = gpui_kit::px(20.)));
    assert!((width(cx) / normal - 1.25).abs() < 0.01);
}

#[gpui_kit::test]
fn a_sequence_diagram_in_captains_answer_is_drawn(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    say(
        cx,
        &app,
        &[
            "```mermaid\nsequenceDiagram\nparticipant A as Browser\nA->>API: hello there\nalt known\nAPI-->>A: page\nelse new\nAPI-->>A: login\nend\n```",
        ],
    );
    app.window(cx, |w, _| {
        let bubble = w.find("captain-msg-0").bounds();
        let drawn = w.find("diagram-canvas").bounds();
        assert!(drawn.size.height > gpui_kit::px(150.), "{drawn:?}");
        assert!(drawn.bottom() < bubble.bottom(), "{drawn:?} in {bubble:?}");
        let texts = gpui_kit::base::test_support::texts(w);
        assert!(!texts.iter().any(|t| t.text().contains("->>")), "{texts:?}");
    });
}

/// Mac mini 12/22: in a narrow window the right side of a diagram was cut off.
#[gpui_kit::test]
fn a_diagram_shrinks_or_turns_to_fit_a_narrow_window(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    say(
        cx,
        &app,
        &["```mermaid\nflowchart LR\na[Browser] --> b[server.js] --> c[pages.js]\n```"],
    );
    let drawn = |cx: &mut TestAppContext, width: f32| {
        cx.simulate_window_resize(
            app.handle.into(),
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(820.)),
        );
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let bubble = w.find("captain-msg-0").bounds();
            let drawn = w.find("diagram-canvas").bounds();
            assert!(
                bubble.left() <= drawn.left() && drawn.right() <= bubble.right(),
                "{width}: {drawn:?} in {bubble:?}"
            );
            assert!(
                drawn.bottom() < bubble.bottom(),
                "{width}: {drawn:?} in {bubble:?}"
            );
            drawn.size
        })
    };
    let wide = drawn(cx, 1280.);
    // Below 1080 px the cards sit above the chat, so only a very narrow window squeezes it.
    let narrow = drawn(cx, 480.);
    assert!(wide.width > wide.height, "{wide:?}");
    assert!(narrow.height > narrow.width, "{narrow:?}");
}

/// `/bin/sh` as the login shell: `shopt` and `[[` are not its own.
#[test]
fn a_bash_block_runs_in_bash() {
    let code = "shopt -s nullglob\n[[ -n $BASH_VERSION ]] && echo \"it's $PWD\" \"${CAPTAIN_RUN-gone}\"\nexit 3";
    let a = run_block::argv(&run_block::command("bash", code).unwrap(), "/", "/bin/sh");
    let out = std::process::Command::new(&a[0])
        .args(&a[1..])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(said, format!("$ {code}\nit's / gone\n"));
    assert_eq!(out.status.code(), Some(3));
}

/// A message that comes just before a press puts its own ▶ under the pointer (LD24, 12/23).
#[gpui_kit::test]
fn a_command_that_just_came_does_not_run_from_a_press_meant_for_the_last(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let block = |cmd: &str| format!("```sh\n{cmd}\n```");
    let (old, new) = (block("echo old"), block("echo new"));
    say(cx, &app, &[&old]);
    app.window(cx, |_, _| ());
    say(cx, &app, &[&old, &new]);
    let press = |cx: &mut TestAppContext| {
        app.window(cx, |w, cx| {
            w.within("captain-msg-1").click("run-block-0-run", cx);
        });
        cx.run_until_parked();
        app.window(cx, |w, _| {
            w.try_find("captain-run")
                .map(|r| r.label().unwrap_or_default().to_owned())
        })
    };
    assert_eq!(press(cx), None);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    let ran = press(cx).expect("it runs once it stood still");
    assert!(ran.starts_with("echo new"), "{ran}");
}

/// A press right after scrolling by hand is for the command it lands on.
#[gpui_kit::test]
fn a_command_runs_right_after_the_person_scrolled_to_it(cx: &mut TestAppContext) {
    let app = support::open(cx, support::sample());
    let blocks: Vec<String> = (0..12).map(|i| format!("```sh\necho {i}\n```")).collect();
    let all: Vec<&str> = blocks.iter().map(String::as_str).collect();
    say(cx, &app, &all);
    let at =
        |cx: &mut TestAppContext| app.window(cx, |w, _| w.find("captain-msg-9").bounds().top());
    let before = at(cx);
    app.window(cx, |w, cx| {
        w.scroll(
            "captain-chat",
            gpui_kit::ScrollDelta::Pixels(gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(40.))),
            cx,
        );
    });
    cx.run_until_parked();
    assert_ne!(at(cx), before, "the chat scrolled");
    app.window(cx, |w, cx| {
        w.within("captain-msg-9").click("run-block-0-run", cx);
    });
    cx.run_until_parked();
    app.window(cx, |w, _| assert!(w.try_find("captain-run").is_some()));
}
