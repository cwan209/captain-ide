//! Headless test of the Captain panel's keyboard focus when its terminal goes away while someone
//! types in it: with the run, or under the trust card. What they type next must not be lost.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::sync::{Arc, Mutex};

use captain_desktop::app::{nav, shell};
use captain_desktop::store::Store;
use captain_desktop::store::model::{Ask, Data, Run};
use captain_desktop::term::pane::{Connect, TermPane};
use captain_desktop::term::source::Source;
use captain_desktop::views::captain::view::CaptainPanel;
use gpui_kit::prelude::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Context, TestAppContext, base::Root, px, size};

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

/// Types "ls" in Captain's terminal, changes the data with `gone`, types "你好" and Enter without
/// a click; gives what the terminal got and what was sent to Captain from the input box.
fn type_across(cx: &mut TestAppContext, gone: impl FnOnce(&mut Data)) -> (String, Vec<String>) {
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
    let step = |cx: &mut TestAppContext, f: &dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App)| {
        cx.update_window(win.into(), |_, w, cx| {
            w.render_frame(cx);
            f(w, cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    // ⌘J: the terminal shows and has the keys.
    step(cx, &|w, cx| w.press(shell::KEYS[4], cx));
    step(cx, &|w, cx| {
        w.press("l", cx);
        w.press("s", cx);
    });
    cx.update(|cx| {
        store.update(cx, |s, cx| {
            let mut d = s.data().clone();
            gone(&mut d);
            s.set_data(d, cx);
        });
    });
    cx.run_until_parked();
    step(cx, &|w, cx| w.input("你好", cx));
    step(cx, &|w, cx| w.press("enter", cx));
    let calls = cx.update(|cx| store.read(cx).fake_calls());
    let sent = calls
        .iter()
        .filter(|c| c.params["text"].is_string())
        .map(|c| c.params["text"].as_str().unwrap().to_owned())
        .collect();
    let got = String::from_utf8(typed.lock().unwrap().clone()).unwrap();
    (got, sent)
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
    let (terminal, sent) = type_across(cx, |d| {
        d.loose_asks.push(Ask {
            id: "a_trust".into(),
            kind: "stuck".into(),
            body: "Claude has not been trusted in the workspace /w/repos, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\".".into(),
            state: "open".into(),
            route_to: "user".into(),
            ..Ask::default()
        });
    });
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
