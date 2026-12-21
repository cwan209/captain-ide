//! Headless test of the settings page (line N): the file's values, defaults, and no secrets.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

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
        size(px(1000.), px(800.)),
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
        assert_eq!(
            w.find("setting-browser.headed").label(),
            Some("是（显示窗口）（默认）")
        );
        assert!(w.try_find_by_label("hunter2").is_none());
    })
    .unwrap();
}
