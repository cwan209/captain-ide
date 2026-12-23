//! Headless test of the text size: ⌘+ / ⌘- and the menu's actions resize the open window at once
//! (its rem size, which all text follows), the choice is kept, and light/dark does not undo it.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use captain_desktop::app::shell::{LightMode, NormalText, SIZE_KEYS};
use captain_desktop::ui::text_size;
use gpui_kit::TestAppContext;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::test::TestWindowExt as _;

/// The window's rem size, the code size, and how tall the breadcrumb is.
fn sizes(app: &support::TestApp, cx: &mut TestAppContext) -> (f32, f32, f32) {
    app.window(cx, |w, cx| {
        (
            w.rem_size().into(),
            cx.theme().mono_font_size.into(),
            w.find("crumb-1").bounds().size.height.into(),
        )
    })
}

#[gpui_kit::test]
fn keys_and_menu_resize_the_text_and_it_is_remembered(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = text_size::path(home.path());
    let app = support::open(cx, support::sample());
    cx.update(|cx| text_size::install(file.clone(), cx));
    app.go(cx, Route::task("t_a"));
    let normal = sizes(&app, cx);
    assert!((normal.0 - 16.).abs() < 0.01 && (normal.1 - 13.).abs() < 0.01);

    // Both ways to type ⌘+: with Shift and without.
    app.window(cx, |w, cx| w.press(SIZE_KEYS[0], cx));
    app.window(cx, |w, cx| w.press(SIZE_KEYS[1], cx));
    let larger = sizes(&app, cx);
    assert!((larger.0 - 20.).abs() < 0.01, "{larger:?}");
    assert!(larger.1 > normal.1 && larger.2 > normal.2, "{larger:?}");
    assert_eq!(text_size::load(&file), 125);
    // Still on the page: none of these keys is Home's.
    assert_eq!(app.route(cx), Route::task("t_a"));

    // Another theme brings its own colours, not its own size.
    cx.update(|cx| cx.dispatch_action(&LightMode));
    cx.run_until_parked();
    assert_eq!(sizes(&app, cx), larger);

    app.window(cx, |w, cx| w.press(SIZE_KEYS[2], cx));
    assert_eq!(text_size::load(&file), 110);
    app.window(cx, |w, cx| w.press(SIZE_KEYS[3], cx));
    assert_eq!(sizes(&app, cx), normal);
    assert_eq!(app.route(cx), Route::task("t_a"));
    app.window(cx, |w, cx| w.press(SIZE_KEYS[2], cx));
    cx.update(|cx| cx.dispatch_action(&NormalText));
    cx.run_until_parked();
    assert_eq!(text_size::load(&file), text_size::NORMAL);

    // The settings page has the same three, and says the size.
    app.go(cx, Route::Settings);
    app.window(cx, |w, cx| w.click("text-larger", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("text-normal").label(), Some("110%"));
    });
    assert_eq!(text_size::load(&file), 110);
    app.window(cx, |w, cx| w.click("text-normal", cx));
    assert_eq!(text_size::load(&file), text_size::NORMAL);
}
