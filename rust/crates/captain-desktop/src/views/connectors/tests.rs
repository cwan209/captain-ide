use std::time::{Duration, Instant};

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::*;
use crate::views::Call;

fn item(name: &str, state: &str, roles: &[&str]) -> Value {
    json!({"name": name, "url": "https://mcp.example.com/sse", "roles": roles,
        "autoApprove": ["search"], "state": state, "expiresAt": null, "lastError": null})
}

fn list(items: &[Value]) -> Vec<Conn> {
    parse_list(&json!({"items": items})).unwrap_or_else(|e| panic!("{e}"))
}

fn checked(c: Call) -> Call {
    Api::get()
        .and_then(|a| a.check_params(c.method, &c.params))
        .unwrap_or_else(|e| panic!("{} {}: {e}", c.method, c.params));
    c
}

#[test]
fn list_is_checked_and_status_reads_plainly() {
    let items = list(&[
        item("jira", "connected", &["worker"]),
        item("slack", "needs_login", &[]),
    ]);
    assert_eq!(items[0].status(), Status::Connected);
    assert_eq!(items[1].status_text(), "要登录");
    assert_eq!(items[0].tools_text(), "可以读取，另外允许 search");
    let mut broken = items[1].clone();
    broken.state = "error".into();
    broken.last_error = Some("discovery failed".into());
    assert_eq!(broken.status_text(), "出错：discovery failed");
    // A token or an unknown field in the answer is refused, not shown.
    let bad = json!({"items": [{"name": "x", "token": "secret"}]});
    assert!(parse_list(&bad).is_err());
}

#[test]
fn sign_in_opens_the_page_then_waits_for_connected() {
    let mut p = Page::default();
    p.set(list(&[item("jira", "needs_login", &[])]));
    assert_eq!(p.selected.as_deref(), Some("jira"));
    let c = checked(p.act(Act::Login("jira".into())));
    assert_eq!(c.method, "connector.login");
    let t0 = Instant::now();
    let r = json!({"authorizeUrl": "https://auth.example.com/a?x=1", "expiresAt": "2026-12-20T03:00:00Z"});
    assert_eq!(
        p.answer(Ok(r), t0).as_deref(),
        Some("https://auth.example.com/a?x=1")
    );
    assert!(p.wants_reload(t0, t0 + PENDING_RELOAD));
    assert!(!p.wants_reload(t0, t0 + Duration::from_millis(500)));
    // Nothing pending → no reading again: there is nothing to wait for.
    p.set(list(&[item("jira", "connected", &[])]));
    assert_eq!(p.notice, Some(("jira 已连接".into(), false)));
    assert!(p.pending.is_none());
    assert!(!p.wants_reload(t0, t0 + Duration::from_secs(60)));
}

#[test]
fn pasted_address_completes_the_sign_in() {
    let mut p = Page::default();
    let c = checked(p.act(Act::Complete("  http://127.0.0.1:7/cb?code=1  ".into())));
    assert_eq!(c.params["url"], "http://127.0.0.1:7/cb?code=1");
    let r = json!({"connector": item("jira", "connected", &[])});
    assert_eq!(p.answer(Ok(r), Instant::now()), None);
    assert_eq!(p.notice, Some(("jira 已连接".into(), false)));
}

#[test]
fn tools_and_roles() {
    let mut p = Page::default();
    p.set(list(&[item("jira", "connected", &["worker", "captain"])]));
    let c = checked(p.act(Act::SetTools(
        "jira".into(),
        "search，get_issue search\n".into(),
    )));
    assert_eq!(c.params["autoApprove"], json!(["search", "get_issue"]));
    let c = checked(p.act(Act::SetTools("jira".into(), " ".into())));
    assert_eq!(c.params["autoApprove"], json!([]));
    p.answer(
        Ok(json!({"connector": item("jira", "connected", &[])})),
        Instant::now(),
    );
    assert_eq!(p.notice, Some(("jira：只能读取".into(), false)));
    // Toggling keeps the daemon's role order.
    let c = checked(p.act(Act::ToggleRole("jira".into(), "leader")));
    assert_eq!(c.params["roles"], json!(["captain", "leader", "worker"]));
    let c = checked(p.act(Act::ToggleRole("jira".into(), "worker")));
    assert_eq!(c.params["roles"], json!(["captain"]));
}

#[test]
fn remove_is_sent_confirmed_and_selection_falls_back() {
    let mut p = Page::default();
    p.set(list(&[
        item("a", "connected", &[]),
        item("b", "connected", &[]),
    ]));
    p.selected = Some("b".into());
    let c = checked(p.act(Act::Remove("b".into())));
    assert!(c.confirmed);
    p.answer(Ok(json!({"removed": true})), Instant::now());
    p.set(list(&[item("a", "connected", &[])]));
    assert_eq!(p.selected.as_deref(), Some("a"), "selection falls back");
}

#[test]
fn add_selects_the_new_one_and_errors_say_what_failed() {
    let mut p = Page::default();
    let c = checked(p.act(Act::Add {
        name: " linear ".into(),
        url: "https://mcp.linear.app/sse".into(),
    }));
    assert_eq!(c.params["name"], "linear");
    p.answer(
        Ok(json!({"connector": item("linear", "needs_login", &[])})),
        Instant::now(),
    );
    assert_eq!(p.selected.as_deref(), Some("linear"));
    p.act(Act::Login("linear".into()));
    let e =
        CaptainError::new(ErrorCode::Validation, "no OAuth metadata").with_hint("check the URL");
    assert_eq!(p.answer(Err(e), Instant::now()), None);
    assert_eq!(
        p.notice,
        Some(("登录失败：no OAuth metadata（check the URL）".into(), true))
    );
    assert!(p.pending.is_none());
}

#[test]
fn adding_without_a_name_or_an_address_says_which() {
    let mut p = Page::default();
    for (name, url, missing) in [
        ("", " ", "名字和地址还没填"),
        ("", "https://x.dev", "名字还没填"),
        ("x", "", "地址还没填"),
    ] {
        assert_eq!(p.add(name, url), None);
        assert_eq!(p.notice, Some((missing.into(), true)));
    }
    assert!(p.add("x", "https://x.dev").is_some());
}

#[test]
fn a_name_in_capitals_and_an_address_without_https_are_taken() {
    let act = Page::default().add(" Atlassian", "mcp.example.com/mcp ");
    assert_eq!(
        act,
        Some(Act::Add {
            name: "atlassian".into(),
            url: "https://mcp.example.com/mcp".into()
        })
    );
}
