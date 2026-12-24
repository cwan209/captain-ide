//! Headless tests of the connectors page (line N): the list, sign-in, roles, removal.
#![cfg(any(target_os = "macos", captain_desktop_linux))]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use captain_desktop::app::routes::Route;
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt as _;
use serde_json::{Value, json};

fn conn(name: &str, state: &str) -> Value {
    json!({"name": name, "url": "https://mcp.example.com/sse", "roles": ["worker"],
        "autoApprove": ["search"], "state": state, "expiresAt": null, "lastError": null})
}

fn answers(method: &str) -> Value {
    match method {
        "connector.list" => {
            json!({"items": [conn("jira", "connected"), conn("slack", "needs_login")]})
        }
        "connector.login" => {
            json!({"authorizeUrl": "https://auth.example.com/a", "expiresAt": "2026-12-20T05:00:00Z"})
        }
        "connector.set" => json!({"connector": conn("jira", "connected")}),
        "connector.remove" => json!({"removed": true}),
        _ => json!({}),
    }
}

fn open(cx: &mut TestAppContext) -> support::TestApp {
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store
            .update(cx, |s, _| s.answer_with(|m, _| Ok(answers(m))));
    });
    app.go(cx, Route::Connectors);
    app
}

#[gpui_kit::test]
fn rows_show_status_and_sign_in_shows_the_address(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, _| {
        assert_eq!(w.find("status-jira").label(), Some("已连接"));
        assert_eq!(w.find("status-slack").label(), Some("要登录"));
        // The first connector is selected on load and its allow-list is ready to edit.
        assert_eq!(w.find("tools-input").value(), Some("search"));
    });
    app.window(cx, |w, cx| w.click("login-slack", cx));
    let calls = app.calls(cx);
    let login = calls
        .iter()
        .find(|c| c.method == "connector.login")
        .expect("login");
    assert_eq!(login.params, json!({"name": "slack"}));
    app.window(cx, |w, _| {
        assert_eq!(
            w.find("pending-url").label(),
            Some("https://auth.example.com/a")
        );
    });
    // It went to GPUI, whose test platform opens nothing: no real tab on the machine this runs on.
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://auth.example.com/a")
    );
}

#[gpui_kit::test]
fn roles_toggle_and_remove_asks_first(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| {
        assert_eq!(w.find("role-jira-captain").label(), Some("Quoll"));
        assert_eq!(w.find("role-jira-leader").label(), Some("负责人"));
        w.click("role-jira-leader", cx);
    });
    let calls = app.calls(cx);
    let set = calls
        .iter()
        .find(|c| c.method == "connector.set")
        .expect("set");
    assert_eq!(
        set.params,
        json!({"name": "jira", "roles": ["leader", "worker"]})
    );
    app.window(cx, |w, cx| w.right_click("conn-jira", cx));
    app.window(cx, |w, cx| w.press("d", cx));
    app.window(cx, |w, cx| w.press("tab", cx));
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let rm = calls
        .iter()
        .find(|c| c.method == "connector.remove")
        .expect("removed");
    assert!(rm.confirmed);
    assert_eq!(rm.params, json!({"name": "jira"}));
}

/// Luke 12/21: a Slack allow-list of dozens of tools pushed the role chips past the page's right
/// edge, under the Captain panel. Now the row wraps and the list folds to one line.
#[gpui_kit::test]
fn long_allow_list_folds_and_chips_stay_on_the_page(cx: &mut TestAppContext) {
    let tools: Vec<String> = (0..24)
        .map(|i| format!("slack_list_channel_members_{i}"))
        .collect();
    let app = support::open(cx, support::sample());
    cx.update(|cx| {
        app.store.update(cx, |s, _| {
            s.answer_with(move |m, _| {
                Ok(if m == "connector.list" {
                    let mut c = conn("slack", "connected");
                    c["autoApprove"] = json!(tools.clone());
                    c["roles"] = json!(["captain"]);
                    json!({"items": [c]})
                } else {
                    answers(m)
                })
            });
        });
    });
    app.go(cx, Route::Connectors);
    for width in [1280., 900., 700.] {
        cx.simulate_window_resize(
            app.handle.into(),
            gpui_kit::size(gpui_kit::px(width), gpui_kit::px(820.)),
        );
        cx.run_until_parked();
        app.window(cx, |w, _| {
            let page = w.find("connectors").bounds();
            for id in ["role-slack-verifier", "login-slack", "tools-more-slack"] {
                let b = w.find(id).bounds();
                assert!(
                    b.right() <= page.right() && b.left() >= page.left(),
                    "{id} {b:?} outside page {page:?} at width {width}"
                );
            }
        });
    }
    let folded = app.window(cx, |w, _| w.find("tools-slack").bounds().size.height);
    app.window(cx, |w, cx| w.click("tools-more-slack", cx));
    app.window(cx, |w, _| {
        let open = w.find("tools-slack").bounds().size.height;
        assert!(open > folded * 2., "all tools shown: {open} vs {folded}");
    });
}

/// Switching the language builds the page again; what was typed went with the old one (12/22).
#[gpui_kit::test]
fn half_written_boxes_survive_the_page_being_built_again(cx: &mut TestAppContext) {
    let app = open(cx);
    let again = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.set_global(captain_desktop::ui::language::Switched));
        cx.run_until_parked();
    };
    let value = |cx: &mut TestAppContext, id: &'static str| {
        app.window(cx, |w, _| w.find(id).value().unwrap_or("").to_owned())
    };
    for (id, text) in [
        ("tools-input", ", create_issue"),
        ("add-name", "wiki"),
        ("add-url", "https://mcp.example.com/wiki"),
    ] {
        app.window(cx, |w, cx| w.click(id, cx));
        app.window(cx, |w, cx| w.press("end", cx));
        app.window(cx, |w, cx| w.input(text, cx));
    }
    again(cx);
    assert_eq!(value(cx, "tools-input"), "search, create_issue");
    assert_eq!(value(cx, "add-name"), "wiki");
    // Only on its own connector.
    app.window(cx, |w, cx| w.click("conn-slack", cx));
    assert_eq!(value(cx, "tools-input"), "search");
    app.window(cx, |w, cx| w.click("conn-jira", cx));
    assert_eq!(value(cx, "tools-input"), "search, create_issue");
    // Taken by the daemon: neither comes back.
    app.window(cx, |w, cx| w.click("tools-save", cx));
    app.window(cx, |w, cx| w.click("add", cx));
    assert_eq!(value(cx, "add-url"), "");
    again(cx);
    assert_eq!(value(cx, "tools-input"), "search");
    assert_eq!(value(cx, "add-name"), "");
}

#[gpui_kit::test]
fn adding_says_what_is_missing_and_empties_the_form_once_done(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| w.click("add", cx));
    app.window(cx, |w, cx| {
        assert_eq!(w.find("add-error").label(), Some("名字和地址还没填"));
        w.click("add-name", cx);
        w.input("linear", cx);
        w.click("add-url", cx);
        w.input("https://mcp.example.com/sse", cx);
    });
    assert!(app.calls(cx).iter().all(|c| c.method != "connector.add"));
    app.window(cx, |w, cx| w.click("add", cx));
    app.window(cx, |w, _| {
        assert_eq!(w.find("notice").label(), Some("已添加 linear，点“登录”"));
        assert_eq!(w.find("add-name").value(), Some(""));
        assert_eq!(w.find("add-url").value(), Some(""));
    });
}

/// The page lives on out of sight. Shown again it had the old list, and a role clicked there did
/// the opposite of what it said (12/23).
#[gpui_kit::test]
fn shown_again_it_reads_the_list_again(cx: &mut TestAppContext) {
    let app = open(cx);
    let read = |cx: &mut TestAppContext| {
        let calls = app.calls(cx);
        calls
            .iter()
            .filter(|c| c.method == "connector.list")
            .count()
    };
    app.go(cx, Route::Archive);
    let before = read(cx);
    app.go(cx, Route::Connectors);
    assert_eq!(read(cx), before + 1);
}
