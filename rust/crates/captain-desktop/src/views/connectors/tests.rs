use std::time::{Duration, Instant};

use captain_protocol::{Api, CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::page::SHOWN_RELOAD;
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
    let c = checked(p.act(&Act::Login("jira".into())));
    assert_eq!(c.method, "connector.login");
    let t0 = Instant::now();
    let r = json!({"authorizeUrl": "https://auth.example.com/a?x=1", "expiresAt": "2026-12-20T03:00:00Z"});
    assert_eq!(
        p.answer(Act::Login("jira".into()), Ok(r), t0).as_deref(),
        Some("https://auth.example.com/a?x=1")
    );
    assert!(p.wants_reload(false, t0, t0 + PENDING_RELOAD));
    assert!(!p.wants_reload(false, t0, t0 + Duration::from_millis(500)));
    // Nothing pending → no reading again: there is nothing to wait for.
    p.set(list(&[item("jira", "connected", &[])]));
    assert_eq!(p.notice, Some(("jira 已连接".into(), false)));
    assert!(p.pending.is_none());
    assert!(!p.wants_reload(false, t0, t0 + Duration::from_secs(60)));
    // In view it is read all the same: a sign-in ends with no event.
    assert!(p.wants_reload(true, t0, t0 + SHOWN_RELOAD));
}

/// It said "connected" at once and took the paste box away, before anyone had signed in (12/23).
#[test]
fn signing_in_again_waits_for_the_new_sign_in() {
    let connected = |until: &str| {
        let mut c = item("jira", "connected", &[]);
        c["expiresAt"] = json!(until);
        list(&[c])
    };
    let mut p = Page::default();
    p.set(connected("2026-12-23T10:00:00.000Z"));
    let page = json!({"authorizeUrl": "https://auth.example.com/a"});
    p.answer(Act::Login("jira".into()), Ok(page), Instant::now());
    p.set(connected("2026-12-23T10:00:00.000Z"));
    assert!(p.pending.is_some());
    p.set(connected("2026-12-23T11:00:00.000Z"));
    assert!(p.pending.is_none());
    assert_eq!(p.notice, Some(("jira 已连接".into(), false)));
    // Ended later: it no longer says so under a row that says it ended.
    p.set(list(&[item("jira", "error", &[])]));
    assert_eq!(p.notice, None);
}

#[test]
fn a_row_says_why_it_fails_in_the_apps_words() {
    let text = |e: &str| {
        let mut c = item("jira", "error", &[]);
        c["lastError"] = json!(e);
        list(&[c])[0].status_text()
    };
    let ended = "the sign-in has expired or was revoked; sign in again (capi connector login jira)";
    assert_eq!(text(ended), "登录过期或被撤销");
    assert_eq!(text("refresh failed: HTTP 500"), "续登录失败：HTTP 500");
    assert_eq!(text("HTTP 404"), "出错：HTTP 404");
}

#[test]
fn pasted_address_completes_the_sign_in() {
    let mut p = Page::default();
    let c = checked(p.act(&Act::Complete("  http://127.0.0.1:7/cb?code=1  ".into())));
    assert_eq!(c.params["url"], "http://127.0.0.1:7/cb?code=1");
    let r = json!({"connector": item("jira", "connected", &[])});
    assert_eq!(
        p.answer(Act::Complete(String::new()), Ok(r), Instant::now()),
        None
    );
    assert_eq!(p.notice, Some(("jira 已连接".into(), false)));
}

#[test]
fn tools_and_roles() {
    let mut p = Page::default();
    p.set(list(&[item("jira", "connected", &["worker", "captain"])]));
    let c = checked(p.act(&Act::SetTools(
        "jira".into(),
        "search，get_issue search\n".into(),
    )));
    assert_eq!(c.params["autoApprove"], json!(["search", "get_issue"]));
    let c = checked(p.act(&Act::SetTools("jira".into(), " ".into())));
    assert_eq!(c.params["autoApprove"], json!([]));
    p.answer(
        Act::SetTools("jira".into(), " ".into()),
        Ok(json!({"connector": item("jira", "connected", &[])})),
        Instant::now(),
    );
    assert_eq!(p.notice, Some(("jira：只能读取".into(), false)));
    // Toggling keeps the daemon's role order.
    let c = checked(p.act(&Act::ToggleRole("jira".into(), "leader")));
    assert_eq!(c.params["roles"], json!(["captain", "leader", "worker"]));
    let c = checked(p.act(&Act::ToggleRole("jira".into(), "worker")));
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
    let c = checked(p.act(&Act::Remove("b".into())));
    assert!(c.confirmed);
    p.answer(
        Act::Remove("b".into()),
        Ok(json!({"removed": true})),
        Instant::now(),
    );
    p.set(list(&[item("a", "connected", &[])]));
    assert_eq!(p.selected.as_deref(), Some("a"), "selection falls back");
}

#[test]
fn add_selects_the_new_one_and_errors_say_what_failed() {
    let mut p = Page::default();
    let add = Act::Add {
        name: " linear ".into(),
        url: "https://mcp.linear.app/sse".into(),
    };
    let c = checked(p.act(&add));
    assert_eq!(c.params["name"], "linear");
    p.answer(
        add,
        Ok(json!({"connector": item("linear", "needs_login", &[])})),
        Instant::now(),
    );
    assert_eq!(p.selected.as_deref(), Some("linear"));
    p.act(&Act::Login("linear".into()));
    let e =
        CaptainError::new(ErrorCode::Validation, "no OAuth metadata").with_hint("check the URL");
    assert_eq!(
        p.answer(Act::Login("linear".into()), Err(e), Instant::now()),
        None
    );
    assert_eq!(
        p.notice,
        Some(("登录失败：no OAuth metadata（check the URL）".into(), true))
    );
    assert!(p.pending.is_none());
}

#[test]
fn a_wrong_add_form_says_what_is_wrong_and_sends_nothing() {
    let mut p = Page::default();
    p.set(list(&[item("jira", "connected", &[])]));
    for (name, url, why) in [
        ("", " ", "名字和地址还没填"),
        ("", "https://x.dev", "名字还没填"),
        ("x", "", "地址还没填"),
        ("Jira Cloud", "https://x.dev", "名字只能用小写字母"),
        ("2x", "https://x.dev", "名字只能用小写字母"),
        ("jira", "https://x.dev", "已经有叫 jira 的连接器了"),
        ("x", "http://x.dev", "地址要以 https:// 开头"),
    ] {
        assert_eq!(p.add(name, url), None);
        let said = p.add_error.clone().unwrap_or_default();
        assert!(said.starts_with(why), "{said}");
    }
    assert!(p.add(" x ", " https://x.dev ").is_some());
    assert_eq!(p.add_error, None);
}

/// Finding the sign-in page takes seconds: a role given meanwhile took the sign-in's answer, and
/// no page opened (12/23).
#[test]
fn an_action_during_a_sign_in_does_not_take_its_answer() {
    let mut p = Page::default();
    p.set(list(&[item("jira", "needs_login", &["worker"])]));
    let (login, role) = (
        Act::Login("jira".into()),
        Act::ToggleRole("jira".into(), "leader"),
    );
    checked(p.act(&login));
    checked(p.act(&role));
    let now = Instant::now();
    let set = json!({"connector": {"roles": ["leader", "worker"]}});
    assert_eq!(p.answer(role, Ok(set), now), None);
    let said = |p: &Page| p.notice.clone().unwrap().0;
    assert_eq!(
        said(&p),
        "jira：给 leader, worker。正在跑的 leader 停下后，你再给它发消息时才用得上"
    );
    for (roles, words) in [
        (json!(["worker"]), "jira：给 worker"),
        (json!([]), "jira：现在没有 agent 能用"),
    ] {
        let set = json!({"connector": {"roles": roles}});
        p.answer(Act::ToggleRole("jira".into(), "leader"), Ok(set), now);
        assert_eq!(said(&p), words);
    }
    let page = json!({"authorizeUrl": "https://auth.example.com/a"});
    let open = p.answer(login, Ok(page), now);
    assert_eq!(open.as_deref(), Some("https://auth.example.com/a"));
}

#[test]
fn a_tool_name_that_does_not_fit_is_named() {
    let mut p = Page::default();
    let act = Act::SetTools("jira".into(), "search, bad!".into());
    let e = CaptainError::new(
        ErrorCode::Validation,
        "invalid connector.set params: autoApprove.1: \"bad!\" must be letters",
    );
    assert_eq!(p.answer(act, Err(e), Instant::now()), None);
    let said = p.notice.unwrap_or_default().0;
    assert!(
        said.starts_with("没保存：") && said.contains("“bad!”"),
        "{said}"
    );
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
