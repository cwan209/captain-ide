//! Headless test of the 语言 menu: English with no saved choice, the menu switches the app's
//! words and keeps the choice for the next start. One test in its own binary: switching sets the
//! app-wide flag, which other tests running in parallel would see.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::shell::{Chinese, English, SystemLanguage};
use captain_desktop::t;
use captain_desktop::ui::language::{self, Language};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;

#[gpui_kit::test]
fn english_by_default_and_the_menu_switches_and_remembers(cx: &mut TestAppContext) {
    let home = tempfile::tempdir().unwrap();
    let file = language::path(home.path());
    cx.update(|cx| language::install(file.clone(), cx));
    let app = support::open(cx, support::sample());
    assert!(language::english());
    // Written without a choice made: the daemon goes by this file.
    assert!(file.exists());

    cx.update(|cx| cx.dispatch_action(&Chinese));
    cx.run_until_parked();
    assert!(!language::english());
    assert_eq!(t!("新任务", "New task"), "新任务");
    assert_eq!(language::load(&file), Language::Chinese);

    cx.update(|cx| cx.dispatch_action(&English));
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(language::current(cx), Language::English));
    assert!(language::english());
    assert_eq!(t!("新任务", "New task"), "New task");
    // The open window follows: the frame rebuilt its pages in English.
    app.window(cx, |w, _| {
        assert_eq!(w.find("tray").label(), Some("Needs you · 1"));
        assert_eq!(w.find("captain-input").label(), Some("Talk to Quoll"));
    });
    assert_eq!(language::load(&file), Language::English);

    cx.update(|cx| cx.dispatch_action(&SystemLanguage));
    cx.run_until_parked();
    assert_eq!(language::load(&file), Language::System);
}
