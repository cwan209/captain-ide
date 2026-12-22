//! Headless tests of the Captain panel between its terminal and its input box: the terminal has the
//! panel to itself, and when it goes away while someone types in it (with the run, or under the
//! trust card) what they type next is not lost.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::sync::{Arc, Mutex};

use captain_desktop::app::{nav, shell};
use captain_desktop::store::Store;
use captain_desktop::store::model::{Ask, Captain, Data, Run};
use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use captain_desktop::views::captain::view::CaptainPanel;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    App, Context, Entity, ExternalPaths, FileDropEvent, InputEvent as _, TestAppContext, Window,
    WindowHandle, base::Root, px, size,
};
use serde_json::json;

fn with_captain() -> Data {
    let mut d = support::sample();
    let run = Run {
        id: "r_cap".into(),
        role: "captain".into(),
        ..Run::default()
    };
    d.runs.insert("r_cap".into(), run);
    d
}

fn trust_ask() -> Ask {
    Ask {
            id: "a_trust".into(),
            kind: "stuck".into(),
            body: "Claude has not been trusted in the workspace /w/repos, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".".into(),
            state: "open".into(),
            route_to: "user".into(),
            ..Ask::default()
        }
}

struct Panel {
    store: Entity<Store>,
    win: WindowHandle<Root>,
    /// The bytes the terminal got.
    typed: Arc<Mutex<Vec<u8>>>,
}

impl Panel {
    /// The Captain panel alone in a window, on the conversation, with a terminal behind it.
    fn open(cx: &mut TestAppContext) -> Self {
        cx.update(gpui_kit::init);
        let store = cx.update(|cx| {
            let s = nav::install(|_| Store::fake(with_captain()), cx).store;
            shell::install(cx);
            s
        });
        let typed = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&typed);
        let win = cx.open_window(
            size(px(900.), px(600.)),
            |window, cx: &mut Context<Root>| {
                let connect: Connect = Box::new(move |_, _| Ok(Source::fed_recording(sink)));
                let pane = cx.new(|cx| TermPane::new("Captain".into(), connect, cx));
                let panel = cx.new(|cx| {
                    let mut p = CaptainPanel::new(window, cx);
                    p.put_pane("r_cap".into(), pane, cx);
                    p
                });
                Root::new(panel, window, cx)
            },
        );
        Self { store, win, typed }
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

    fn change(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Data)) {
        cx.update(|cx| {
            self.store.update(cx, |s, cx| {
                let mut d = s.data().clone();
                f(&mut d);
                s.set_data(d, cx);
            });
        });
        cx.run_until_parked();
    }

    fn has_box(&self, cx: &mut TestAppContext) -> bool {
        self.step(cx, |w, _| w.try_find("captain-input").is_some())
    }

    fn in_terminal(&self) -> String {
        String::from_utf8(self.typed.lock().unwrap().clone()).unwrap()
    }

    /// What went to Captain from the input box.
    fn sent(&self, cx: &mut TestAppContext) -> Vec<String> {
        let calls = cx.update(|cx| self.store.read(cx).fake_calls());
        let texts = calls.iter().filter_map(|c| c.params["text"].as_str());
        texts.map(str::to_owned).collect()
    }
}

/// Types "ls" in Captain's terminal, changes the data with `gone`, types "你好" and Enter without
/// a click; gives what the terminal got and what was sent to Captain from the input box.
fn type_across(cx: &mut TestAppContext, gone: impl FnOnce(&mut Data)) -> (String, Vec<String>) {
    let p = Panel::open(cx);
    // ⌘J: the terminal shows and has the keys.
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    p.step(cx, |w, cx| w.press("l", cx));
    p.step(cx, |w, cx| w.press("s", cx));
    p.change(cx, gone);
    p.step(cx, |w, cx| w.input("你好", cx));
    p.step(cx, |w, cx| w.press("enter", cx));
    (p.in_terminal(), p.sent(cx))
}

#[gpui_kit::test]
fn the_terminal_hides_the_input_box_and_keeps_its_draft(cx: &mut TestAppContext) {
    let p = Panel::open(cx);
    assert!(p.has_box(cx));
    p.step(cx, |w, cx| w.click("captain-input", cx));
    p.step(cx, |w, cx| w.input("草稿", cx));
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    assert!(!p.has_box(cx));
    // The room is the terminal's: it reaches the panel's bottom edge.
    p.step(cx, |w, _| {
        assert_eq!(w.find("term-pane").bounds().bottom(), px(600.));
    });
    p.step(cx, |w, cx| w.press("l", cx));
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    assert!(p.has_box(cx));
    p.step(cx, |w, cx| w.input("续", cx));
    p.step(cx, |w, cx| w.press("enter", cx));
    assert_eq!(p.in_terminal(), "l");
    assert_eq!(p.sent(cx), ["草稿续"]);
}

/// Captain ends under the person's hands in the terminal and `typed` goes into the input box; then
/// Captain is back, and so is its terminal.
fn back_again(cx: &mut TestAppContext, typed: &str) -> Panel {
    let p = Panel::open(cx);
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    // Under the trust card and out again: a fake store cannot attach a new run's terminal.
    p.change(cx, |d| d.loose_asks.push(trust_ask()));
    assert!(p.has_box(cx));
    if !typed.is_empty() {
        p.step(cx, |w, cx| w.input(typed, cx));
    }
    p.change(cx, |d| d.loose_asks.retain(|a| a.id != "a_trust"));
    p
}

#[gpui_kit::test]
fn the_terminal_coming_back_takes_the_keys(cx: &mut TestAppContext) {
    let p = back_again(cx, "");
    assert!(!p.has_box(cx));
    p.step(cx, |w, cx| w.press("l", cx));
    assert_eq!(p.in_terminal(), "l");
}

#[gpui_kit::test]
fn the_terminal_coming_back_does_not_cut_a_message_in_half(cx: &mut TestAppContext) {
    let p = back_again(cx, "写了");
    assert!(p.has_box(cx));
    p.step(cx, |w, cx| w.input("一半", cx));
    p.step(cx, |w, cx| w.press("enter", cx));
    assert_eq!(p.sent(cx), ["写了一半"]);
    assert_eq!(p.in_terminal(), "");
}

#[gpui_kit::test]
fn a_headless_captain_keeps_the_input_box(cx: &mut TestAppContext) {
    let p = Panel::open(cx);
    p.change(cx, |d| {
        d.captain = Some(Captain {
            mode: "headless".into(),
            ..Captain::default()
        });
    });
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    assert!(p.has_box(cx));
}

#[gpui_kit::test]
fn an_image_dropped_on_the_terminal_brings_the_input_box_back(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("drop.png");
    image::RgbaImage::new(8, 8).save(&file).unwrap();
    let p = Panel::open(cx);
    // By the button: GPUI drops no file on anything right after a key press.
    p.step(cx, |w, cx| w.click("captain-mode", cx));
    assert!(!p.has_box(cx));
    p.step(cx, |w, cx| {
        let position = w.find("term-pane").bounds().center();
        let entered = FileDropEvent::Entered {
            position,
            paths: ExternalPaths([file].into_iter().collect()),
        };
        w.dispatch_event(entered.to_platform_input(), cx);
        w.render_frame(cx);
        w.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
    });
    assert!(p.has_box(cx));
    p.step(cx, |w, _| assert!(w.try_find("captain-image-0").is_some()));
}

#[gpui_kit::test]
fn captain_ending_hands_the_keys_to_the_input_box(cx: &mut TestAppContext) {
    let (terminal, sent) = type_across(cx, |d| {
        d.runs.get_mut("r_cap").unwrap().ended_at = Some("2026-12-22T00:00:00Z".into());
    });
    assert_eq!(terminal, "ls");
    assert_eq!(sent, ["你好"]);
}

#[gpui_kit::test]
fn the_trust_card_hands_the_keys_to_the_input_box(cx: &mut TestAppContext) {
    let (terminal, sent) = type_across(cx, |d| d.loose_asks.push(trust_ask()));
    assert_eq!(terminal, "ls");
    assert_eq!(sent, ["你好"]);
}

#[gpui_kit::test]
fn other_news_leaves_the_keys_in_the_terminal(cx: &mut TestAppContext) {
    let (terminal, sent) = type_across(cx, |d| {
        d.bumps.insert("captain".into(), 1);
    });
    assert_eq!(terminal, "ls你好\r");
    assert!(sent.is_empty());
}

/// Quitting the app, or switching its language, lost a half-written message (12/22).
#[gpui_kit::test]
fn a_draft_waits_for_the_next_start(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("desktop-chat-draft.json");
    // Where the panel of a fake store keeps its images.
    let images = std::env::temp_dir()
        .join(format!("captain-desktop-{}", std::process::id()))
        .join("captain/images");
    let draft = |words: &str| {
        format!(
            "> Captain: 做完了\n\n{words}\n\n![a.png]({})",
            images.join("a.png").display()
        )
    };
    let tag = "看 [重写登录流程](captain://task/t_root) 这个";
    std::fs::write(&file, json!({"text": draft(tag)}).to_string()).unwrap();
    cx.update(|cx| captain_desktop::views::captain::draft::install(home.path(), cx));
    let p = Panel::open(cx);
    p.step(cx, |w, _| {
        assert!(w.try_find("captain-image-0").is_some(), "its picture");
    });
    // To the terminal and back: the box has the keys, after the words. A click would hit the tag.
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    p.step(cx, |w, cx| w.press(shell::KEYS[4], cx));
    p.step(cx, |w, cx| w.input("，写完了", cx));
    let whole = draft(&format!("{tag}，写完了"));
    let kept = std::fs::read_to_string(&file).unwrap();
    let kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    assert_eq!(kept["text"], whole);
    p.step(cx, |w, cx| w.press("enter", cx));
    assert_eq!(p.sent(cx), [whole]);
    assert!(!file.exists(), "sent: nothing is kept");
}
