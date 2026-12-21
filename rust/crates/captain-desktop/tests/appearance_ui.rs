//! Headless test of light/dark: dark with no saved choice, the 显示 menu switches every window's
//! theme (code colours included) and keeps the choice for the next start.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use captain_desktop::app::shell::{self, DarkMode, LightMode, SystemMode};
use captain_desktop::ui::appearance::{self, Appearance};
use gpui_kit::TestAppContext;
use gpui_kit::component::ActiveTheme as _;

#[gpui_kit::test]
fn dark_by_default_and_the_menu_switches_and_remembers(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = appearance::path(home.path());
    cx.update(gpui_kit::init);
    cx.update(|cx| {
        appearance::install(file.clone(), cx);
        shell::install(cx);
    });
    cx.update(|cx| {
        assert!(cx.theme().is_dark());
        assert!(cx.theme().highlight_theme.appearance.is_dark());
    });

    cx.update(|cx| cx.dispatch_action(&LightMode));
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(!cx.theme().is_dark());
        assert!(!cx.theme().highlight_theme.appearance.is_dark());
        // Captain's tuned palette survives the switch (grey comments, not gpui-kit's blue).
        let comment = cx.theme().highlight_theme.style.syntax.style("comment");
        assert!(comment.and_then(|c| c.color).is_some_and(|c| c.s < 0.2));
        assert_eq!(appearance::current(cx), Appearance::Light);
    });
    assert_eq!(appearance::load(&file), Appearance::Light);

    // The test platform reports a light system.
    cx.update(|cx| cx.dispatch_action(&SystemMode));
    cx.run_until_parked();
    assert_eq!(appearance::load(&file), Appearance::System);

    cx.update(|cx| cx.dispatch_action(&DarkMode));
    cx.run_until_parked();
    cx.update(|cx| assert!(cx.theme().is_dark()));
    assert_eq!(appearance::load(&file), Appearance::Dark);
}
