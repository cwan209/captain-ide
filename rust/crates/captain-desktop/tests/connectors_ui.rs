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
}

#[gpui_kit::test]
fn roles_toggle_and_remove_asks_first(cx: &mut TestAppContext) {
    let app = open(cx);
    app.window(cx, |w, cx| w.click("role-jira-leader", cx));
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
    app.window(cx, |w, cx| w.press("enter", cx));
    let calls = app.calls(cx);
    let rm = calls
        .iter()
        .find(|c| c.method == "connector.remove")
        .expect("removed");
    assert!(rm.confirmed);
    assert_eq!(rm.params, json!({"name": "jira"}));
}
