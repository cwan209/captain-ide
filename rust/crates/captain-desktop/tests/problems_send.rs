//! Sending the reports' words: address once, a preview of exactly what goes out, then 发送.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::sync::Mutex;

use captain_desktop::app::routes::Route;
use captain_desktop::problems::send::{Endpoint, Words};
use captain_desktop::problems::store::{Problem, Problems};
use captain_desktop::views::problems::{send::Poster, shelf};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use image::RgbaImage;

const ALL: &str = if cfg!(target_os = "macos") {
    "cmd-a"
} else {
    "ctrl-a"
};

/// The app on the list page, with one report.
fn open(home: &std::path::Path, cx: &mut TestAppContext) -> support::TestApp {
    cx.executor().allow_parking();
    let said = Problem {
        text: "字太小".into(),
        page: "任务页 › 报告".into(),
        about: "窗口 1280×820".into(),
        ..Problem::default()
    };
    Problems::new(home)
        .add(said, RgbaImage::new(20, 10), &[])
        .unwrap();
    cx.update(|cx| shelf::install(home, cx));
    let app = support::open(cx, support::sample());
    app.go(cx, Route::Problems);
    app
}

fn sent(cx: &mut TestAppContext) -> bool {
    cx.update(|cx| shelf::shelf(cx).read(cx).list[0].sent)
}

#[gpui_kit::test]
fn the_address_is_asked_once_then_only_the_button_sends_what_is_shown(cx: &mut TestAppContext) {
    static OUT: Mutex<Vec<(Endpoint, Vec<Words>)>> = Mutex::new(Vec::new());
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    cx.update(|cx| {
        cx.set_global(Poster(|to, words| {
            OUT.lock().unwrap().push((to.clone(), words.to_vec()));
            Ok(())
        }));
    });
    app.window(cx, |w, cx| w.click("problems-send", cx));
    app.window(cx, |w, cx| {
        w.click("send-url", cx);
        w.input("http://plain.example", cx);
        w.click("send-token", cx);
        w.input("abc", cx);
        w.click("send-address", cx);
    });
    app.window(cx, |w, cx| {
        assert!(w.find("send-notice").label().unwrap().contains("https://"));
        w.click("send-url", cx);
        w.press(ALL, cx);
        w.input("https://x.example/exec", cx);
        w.click("send-address", cx);
    });
    let to = Endpoint::new("https://x.example/exec", "abc").unwrap();
    assert_eq!(Endpoint::load(tmp.path()), Some(to.clone()));
    app.window(cx, |w, cx| {
        let shown = w.find("send-0").label().unwrap().to_owned();
        assert!(shown.starts_with("字太小 · 任务页 › 报告 · "), "{shown}");
        w.press("enter", cx);
    });
    assert!(OUT.lock().unwrap().is_empty(), "⏎ does not send");
    app.window(cx, |w, cx| w.click("send-now", cx));
    let out = OUT.lock().unwrap().clone();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, to);
    assert_eq!(out[0].1.len(), 1);
    assert_eq!(out[0].1[0].text, "字太小");
    assert!(sent(cx));
    app.window(cx, |w, _| {
        assert!(w.try_find("send-box").is_none(), "the box closed");
        assert!(
            w.try_find("problems-send").is_none(),
            "nothing left to send"
        );
    });
}

#[gpui_kit::test]
fn a_blocked_post_says_so_and_keeps_the_report(cx: &mut TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let app = open(tmp.path(), cx);
    cx.update(|cx| cx.set_global(Poster(|_, _| Err("网络拦了".into()))));
    Endpoint::new("https://x.example/exec", "abc")
        .unwrap()
        .save(tmp.path())
        .unwrap();
    app.window(cx, |w, cx| w.click("problems-send", cx));
    app.window(cx, |w, cx| w.click("send-now", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("send-notice").label(), Some("网络拦了"));
        assert!(w.try_find("send-now").is_some(), "can be tried again");
    });
    assert!(!sent(cx));
}
