//! Headless tests of where typing goes around a command run from a ▶: to the command while it
//! runs (it may ask for a password), to the chat box again once it is over.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_client::TermEvent;
use captain_desktop::app::{nav, shell};
use captain_desktop::store::Store;
use captain_desktop::views::captain::view::CaptainPanel;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{App, Context, Entity, TestAppContext, Window, WindowHandle, base::Root, px, size};

struct Panel {
    store: Entity<Store>,
    view: Entity<CaptainPanel>,
    win: WindowHandle<Root>,
}

impl Panel {
    /// The Captain panel, with half a message in its box and the ▶ of an answer's block clicked.
    fn running(cx: &mut TestAppContext) -> Self {
        cx.update(gpui_kit::init);
        let store = cx.update(|cx| {
            let s = nav::install(|_| Store::fake(support::sample()), cx).store;
            shell::install(cx);
            s.update(cx, |s, _| {
                s.answer_with(|m, _| {
                    Ok(if m == "captain.history" {
                        serde_json::json!({"nextCursor": null, "items": [{"id": "m_1",
                            "runId": "r_1", "turnId": "t", "origin": "user",
                            "kind": "assistant_text", "body": "```bash\nsudo ls\n```", "ok": null,
                            "createdAt": "2026-12-20T00:00:00Z"}]})
                    } else {
                        serde_json::json!({})
                    })
                });
            });
            s
        });
        let mut panel = None;
        let win = cx.open_window(
            size(px(900.), px(700.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| CaptainPanel::new(window, cx));
                panel = Some(view.clone());
                Root::new(view, window, cx)
            },
        );
        let view = panel.expect("the window ran its builder");
        cx.update(|cx| {
            store.update(cx, |s, cx| {
                let mut d = s.data().clone();
                d.bumps.insert("captain".into(), 1);
                s.set_data(d, cx);
            });
        });
        cx.run_until_parked();
        let p = Self { store, view, win };
        p.step(cx, |w, cx| w.click("captain-input", cx));
        p.step(cx, |w, cx| w.input("草稿", cx));
        p.step(cx, |w, cx| w.click("run-block-0-run", cx));
        p
    }

    /// Runs `f` after a fresh frame, then lets effects settle.
    fn step<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let out = cx
            .update_window(self.win.into(), |_, w, cx| {
                w.render_frame(cx);
                f(w, cx)
            })
            .unwrap();
        cx.run_until_parked();
        out
    }

    fn end(&self, cx: &mut TestAppContext) {
        let pane = cx.update(|cx| self.view.read(cx).run_pane().unwrap());
        pane.update(cx, |p, cx| {
            p.feed(
                TermEvent::Ended {
                    state: "exited".into(),
                    exit_code: Some(0),
                },
                cx,
            );
        });
        cx.run_until_parked();
    }

    /// Types `text` and Enter without a click.
    fn enter(&self, cx: &mut TestAppContext, text: &str) {
        self.step(cx, |w, cx| w.input(text, cx));
        self.step(cx, |w, cx| w.press("enter", cx));
    }

    /// What went to Captain from the input box.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<String> {
        let calls = cx.update(|cx| self.store.read(cx).fake_calls());
        let texts = calls.iter().filter_map(|c| c.params["text"].as_str());
        texts.map(str::to_owned).collect()
    }
}

/// Mac mini 12/22 (C21): a password typed for the command went to Captain.
#[gpui_kit::test]
fn typing_goes_to_the_command_until_it_is_closed(cx: &mut TestAppContext) {
    let p = Panel::running(cx);
    p.enter(cx, "hunter2");
    assert!(p.sent(cx).is_empty(), "{:?}", p.sent(cx));
    // It ends with the person typing: the rest does not go to Captain either.
    p.end(cx);
    p.enter(cx, "hunter2");
    assert!(p.sent(cx).is_empty(), "{:?}", p.sent(cx));
    p.step(cx, |w, cx| w.click("captain-run-close", cx));
    p.enter(cx, "续");
    assert_eq!(p.sent(cx), ["草稿续"]);
}

#[gpui_kit::test]
fn a_command_that_asked_nothing_gives_the_keys_back(cx: &mut TestAppContext) {
    let p = Panel::running(cx);
    p.end(cx);
    p.enter(cx, "续");
    assert_eq!(p.sent(cx), ["草稿续"]);
}
