//! Headless test of the settings page (line N): the file's values, defaults, and no secrets.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::Path;

use captain_desktop::app::routes::Route;
use captain_desktop::views::settings::agents_view::AgentsBox;
use captain_desktop::views::settings::view::SettingsPage;
use captain_desktop::views::settings::{Settings, agents};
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

/// The page is kept between visits; the file may have changed meanwhile.
#[gpui_kit::test]
fn coming_back_to_the_page_reads_the_file_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.json");
    std::fs::write(&path, r#"{"git": {"pullRequest": "ready"}}"#).unwrap();
    let app = support::open(cx, support::sample());
    let handle = cx.open_window(
        size(px(1280.), px(1400.)),
        |window, cx: &mut Context<Root>| {
            let view = cx.new(|cx| {
                let page = SettingsPage::new(Settings::load(&path));
                page.follow(window, cx);
                page
            });
            Root::new(view, window, cx)
        },
    );
    std::fs::write(&path, r#"{"git": {"pullRequest": "off"}}"#).unwrap();
    app.go(cx, Route::Settings);
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find("setting-git.pullRequest").label(), Some("off"));
    })
    .unwrap();
}

/// macOS threw away what the app posted, and nothing said so (Mac mini, 12/23).
#[gpui_kit::test]
fn it_says_when_macos_does_not_let_captain_notify(cx: &mut TestAppContext) {
    use captain_desktop::app::{closed, permission, strip};

    let home = tempfile::tempdir().unwrap();
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        cx.set_global(closed::File(closed::path(home.path())));
        captain_desktop::app::nav::go(Route::Settings, cx);
    });
    let shown = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        app.window(cx, |w, cx| {
            w.render_frame(cx);
            w.try_find("settings-notify-denied").is_some()
        })
    };
    assert!(!shown(cx));
    cx.update(|cx| permission::found(false, cx));
    assert!(shown(cx));
    let words = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        app.window(cx, |w, cx| {
            w.render_frame(cx);
            let said = w.try_find("strip-words");
            said.and_then(|s| s.label().map(str::to_owned))
        })
    };
    assert!(words(cx).is_some_and(|w| w.contains("macOS")));
    app.window(cx, |w, cx| w.click("settings-notify-allow", cx));
    assert_eq!(
        cx.opened_url().as_deref(),
        Some(permission::SYSTEM_SETTINGS)
    );
    cx.update(|cx| {
        strip::say("x", cx);
        permission::found(false, cx);
    });
    assert_eq!(words(cx).as_deref(), Some("x"), "said once");
    cx.update(|cx| permission::found(true, cx));
    assert!(!shown(cx));
}

/// Which AI does what is chosen on the page itself; what a program cannot do yet cannot be clicked.
#[gpui_kit::test]
fn the_roles_and_what_does_not_work_are_shown(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let role = |role: &str, chosen: Option<&str>, model: &str, program: &str| {
        let able = if role == "worker" {
            vec!["claude", "codex"]
        } else {
            vec!["claude"]
        };
        serde_json::json!({"role": role, "chosen": chosen, "model": model, "program": program, "able": able})
    };
    let agents = agents::parse(serde_json::json!({
        "programs": [{"program": "claude", "state": "signed_out"}, {"program": "codex", "state": "signed_in"}],
        "roles": [
            role("leader", None, "opus", "claude"),
            role("worker", Some("gpt-6.2-sol"), "gpt-6.2-sol", "codex"),
            role("verifier", None, "haiku", "claude"),
        ],
    }))
    .unwrap();
    let mut open = |width: f32| {
        let agents = agents.clone();
        cx.open_window(
            size(px(width), px(1400.)),
            |window, cx: &mut Context<Root>| {
                let view = cx.new(|cx| {
                    let mut page =
                        SettingsPage::new(Settings::parse(Path::new("/h/config.json"), "{}"));
                    page.with_agents(cx.new(|_| AgentsBox::of(agents)), cx);
                    page
                });
                Root::new(view, window, cx)
            },
        )
    };
    let (handle, narrow) = (open(1280.), open(440.));
    cx.update_window(handle.into(), |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(
            w.find("agent-worker-now").label(),
            Some("用 Codex gpt-6.2-sol")
        );
        assert_eq!(
            w.find("agents-missing").label(),
            Some(
                "Claude 现在用不了，这些做不了：计划和带队、验收、聊天。在终端运行 claude auth login。"
            )
        );
        assert!(w.try_find("agent-worker-model-gpt-6.2-sol").is_some());
        assert!(w.try_find("agent-leader-model-opus").is_none());
        let (now, programs) = ("agent-leader-now", "agent-leader-programs");
        assert!(w.find(programs).bounds().top() < w.find(now).bounds().bottom());
    })
    .unwrap();
    // The choices took all of it, and the role's name stood one letter a line.
    cx.update_window(narrow.into(), |_, w, cx| {
        w.render_frame(cx);
        let programs = w.find("agent-leader-programs").bounds();
        assert!(programs.top() >= w.find("agent-leader-now").bounds().bottom());
        assert!(programs.right() <= px(440.));
    })
    .unwrap();
}
