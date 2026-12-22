//! Headless test of the settings page (line N): the file's values, defaults, and no secrets.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;

use captain_desktop::views::settings::Settings;
use captain_desktop::views::settings::view::SettingsPage;
use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AppContext as _, Context, TestAppContext, base::Root, px, size};

#[gpui_kit::test]
fn shows_values_and_defaults_never_secrets(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let s = Settings::parse(
        Path::new("/h/.captain/config.json"),
        r#"{"git": {"pullRequest": "ready"}, "mcp": {"servers": {"db": {"env": {"PW": "hunter2"}}}}}"#,
    );
    let handle = cx.open_window(
        size(px(1280.), px(1400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| SettingsPage::new(s));
            Root::new(view, window, cx)
        },
    );
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("setting-git.pullRequest").label(), Some("ready"));
        assert_eq!(w.find("setting-mcp.servers").label(), Some("db"));
        assert_eq!(w.find("setting-browser.headed").label(), Some("是（默认）"));
        assert!(w.try_find_by_label("hunter2").is_none());
    })
    .unwrap();
    // A row that is set lights its line in the file; one that is not shows what to write.
    cx.update_window(handle.into(), |_, w, cx| {
        w.click("setting-row-git.pullRequest", cx);
        w.render_frame(cx);
        assert_eq!(
            w.find("settings-line-lit").label(),
            Some("\"pullRequest\": \"ready\"")
        );
        assert!(w.try_find("settings-example").is_none());
        w.click("setting-row-browser.headed", cx);
        w.render_frame(cx);
        assert!(w.try_find("settings-line-lit").is_none());
        assert_eq!(
            w.find("settings-example").label(),
            Some("\"browser\": { \"headed\": true }")
        );
        support::click_label(w, "改过的 2", cx);
        w.render_frame(cx);
        assert!(w.try_find("setting-row-browser.headed").is_none());
        assert!(w.try_find("setting-row-git.pullRequest").is_some());
    })
    .unwrap();
}

/// A narrow window has a short file box: a clicked row still brings its own line into sight.
#[gpui_kit::test]
fn a_narrow_window_scrolls_to_the_line(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let s = Settings::parse(
        Path::new("/h/.captain/config.json"),
        r#"{"git": {"pullRequest": "ready"}, "verify": {"commands": ["a"]}, "browser": {"headed": true,
            "maxRunning": 2}, "trials": {"dailyBudgetUsd": 10}, "one": 1, "two": 2, "three": 3,
            "mcp": {"servers": {"db": {}}}}"#,
    );
    let handle = cx.open_window(
        size(px(900.), px(700.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|_| SettingsPage::new(s));
            Root::new(view, window, cx)
        },
    );
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        support::click_label(w, "改过的 6", cx);
        w.render_frame(cx);
        w.click("setting-row-mcp.servers", cx);
        w.render_frame(cx);
        w.render_frame(cx);
        let file = w.find("settings-file").bounds();
        let line = w.find("settings-line-lit").bounds();
        assert!(line.top() >= file.top() && line.bottom() <= file.bottom());
    })
    .unwrap();
}
