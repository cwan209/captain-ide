//! The same screens in English: each page area converted to `t!`/`tf!` adds a check here that its
//! words switch. The language is set for this test's thread only, so parallel tests keep Chinese.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::{Route, TaskTab};
use captain_desktop::store::model::Ask;
use captain_desktop::ui::language::{Switched, set_for_this_thread};
use gpui_kit::base::test_support;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{ElementId, TestAppContext};

#[gpui_kit::test]
fn frame_home_and_sidebar_speak_english(cx: &mut TestAppContext) {
    set_for_this_thread(Some(true));
    let app = support::open(cx, support::sample());
    app.window(cx, |w, _| {
        assert_eq!(w.find("needs-you").label(), Some("Needs you 1"));
        assert_eq!(w.find("tray").label(), Some("Needs you · 1"));
        assert_eq!(w.find("captain-input").label(), Some("Talk to Quoll"));
    });
    app.go(
        cx,
        Route::Task {
            id: "t_a".into(),
            tab: TaskTab::Plan,
        },
    );
    // What people wrote (the task's title) stays as written.
    app.window(cx, |w, _| {
        assert_eq!(w.find("crumb-1").label(), Some("重写登录流程"));
    });
    let mut d = support::sample();
    d.connected = false;
    d.error = Some("captaind is not running".into());
    app.set_data(cx, d);
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("connection").label(),
            Some("Offline: the Quoll daemon is not running")
        );
    });
    set_for_this_thread(None);
}

#[gpui_kit::test]
fn needs_you_cards_speak_english(cx: &mut TestAppContext) {
    set_for_this_thread(Some(true));
    let app = support::open(cx, support::sample());
    app.go(cx, Route::NeedsYou);
    app.window(cx, |w, _| {
        assert_eq!(w.find("ask-a_1-0").label(), Some("Allow"));
    });
    let mut d = support::sample();
    d.loose_asks.clear();
    app.set_data(cx, d);
    app.window(cx, |w, _| {
        assert_eq!(w.find("needs-you").label(), Some("Nothing needs you"));
        assert!(
            w.find("asks-empty")
                .label()
                .is_some_and(|l| l.starts_with("Nothing"))
        );
    });
    set_for_this_thread(None);
}

#[test]
fn task_menu_and_failures_speak_english() {
    use captain_desktop::views::task::menu::Item;
    set_for_this_thread(Some(true));
    assert_eq!(Item::Start.label(), "Start run");
    assert_eq!(Item::Reopen.label(), "Reopen");
    set_for_this_thread(Some(false));
    assert_eq!(Item::Start.label(), "启动运行");
    set_for_this_thread(None);
}

#[test]
fn plan_page_shows_the_file_words_in_english() {
    use captain_desktop::views::plan::labels::shown;
    let md = "## Plan\n\n_size M · batch 1_\n";
    set_for_this_thread(Some(true));
    assert_eq!(shown(md).text, md);
    // The other pages call them this in English too (exploratory test 12/26).
    let done = shown("能登录\n\n**Done when**\n\n一秒内\n");
    assert_eq!(done.text, "能登录\n\n**Acceptance Criteria**\n\n一秒内\n");
    set_for_this_thread(Some(false));
    assert_eq!(shown(md).text, "## 计划\n\n_大小 M · 批次 1_\n");
    set_for_this_thread(None);
}

/// The tray stays as it is when the language changes; pages are built again. Its answer box kept
/// asking in the old language until its card was answered (exploratory test 12/23).
#[gpui_kit::test]
fn an_open_answer_box_changes_its_language(cx: &mut TestAppContext) {
    set_for_this_thread(Some(false));
    let mut d = support::sample();
    d.loose_asks = vec![Ask {
        id: "a_port".into(),
        kind: "question".into(),
        body: "用哪个端口？".into(),
        options: vec!["8080".into(), "9090".into()],
        state: "open".into(),
        ..Ask::default()
    }];
    let app = support::open(cx, d);
    let hint = |cx: &mut TestAppContext| {
        app.window(cx, |w, _| {
            let all = test_support::snapshots(w);
            let inside = ElementId::from("ask-a_port-input");
            all.iter()
                .find(|e| e.path().contains(&inside) && e.placeholder().is_some())
                .and_then(|e| e.placeholder().map(str::to_owned))
        })
    };
    assert_eq!(hint(cx).as_deref(), Some("自己写回答"));
    set_for_this_thread(Some(true));
    cx.update(|cx| cx.set_global(Switched));
    cx.run_until_parked();
    assert_eq!(hint(cx).as_deref(), Some("Write your own answer"));
    set_for_this_thread(None);
}
