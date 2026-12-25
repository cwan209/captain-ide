//! Headless tests of a web page an agent made, shown in the app (Luke 12/25). There is no web view
//! here, so the page itself says that it can't show and offers the browser.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::views::home::beside;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn a_page_that_cannot_show_here_opens_in_the_browser(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open(cx, support::sample());
    let path = file.to_str().unwrap().to_owned();
    app.go(cx, Route::Reader { path, line: None });
    app.window(cx, |w, _| {
        assert_eq!(w.find("web-name").label(), Some("report.html"));
        let said = w.find("web-failed").label().unwrap().to_owned();
        assert!(said.starts_with("这里显示不了"), "{said}");
    });
    app.window(cx, |w, cx| w.click("web-browser", cx));
    assert_eq!(cx.opened_path(), Some(file));
}

#[gpui_kit::test]
fn at_a_line_its_source_shows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open(cx, support::sample());
    let path = file.to_str().unwrap().to_owned();
    app.go(
        cx,
        Route::Reader {
            path,
            line: Some(1),
        },
    );
    app.window(cx, |w, _| {
        assert!(w.try_find("web-view").is_none());
        assert!(w.try_find("reader-name").is_some());
    });
}

#[gpui_kit::test]
fn on_home_it_stands_beside_the_chat(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.html");
    std::fs::write(&file, "<p>hi").unwrap();
    let app = support::open_wide(cx, support::sample(), 1280.);
    app.go(cx, Route::Home);
    assert!(cx.update(|cx| beside::show_web(file, cx)));
    cx.run_until_parked();
    app.window(cx, |_, _| ());
    assert_eq!(app.route(cx), Route::Home);
    app.window(cx, |w, _| {
        assert_eq!(w.find("beside-name").label(), Some("report.html"));
        let (chat, page) = (
            w.find("captain-input").bounds(),
            w.find("web-view").bounds(),
        );
        assert!(chat.right() <= page.left(), "{chat:?} {page:?}");
    });
    app.window(cx, |w, cx| w.click("beside-close", cx));
    app.window(cx, |w, _| assert!(w.try_find("web-view").is_none()));
}
