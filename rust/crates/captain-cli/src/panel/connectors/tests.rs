use super::*;
use crate::panel::task::testing::{code, key, screen};

fn conn(name: &str, state: &str) -> Conn {
    Conn {
        name: name.into(),
        url: format!("https://mcp.example.com/{name}"),
        roles: vec!["captain".into()],
        auto_approve: Vec::new(),
        state: state.into(),
        expires_at: None,
        last_error: None,
    }
}

#[test]
fn lists_state_roles_tools_and_errors() {
    let mut p = Page::default();
    let mut bad = conn("jira", "error");
    bad.last_error = Some("cannot find how https://x signs in: dns".into());
    let mut ok = conn("slack", "connected");
    ok.auto_approve = vec!["search".into(), "read".into()];
    p.set(vec![bad, ok, conn("wiki", "needs_login")]);
    let s = screen(80, 24, |f| p.draw(f));
    assert!(s.contains("连接器 (3)"), "{s}");
    assert!(s.contains("▸ jira  出错"), "{s}");
    assert!(s.contains("cannot find how https://x signs in: dns"), "{s}");
    assert!(s.contains("slack  已连接"), "{s}");
    assert!(s.contains("允许的工具：search, read"), "{s}");
    assert!(s.contains("wiki  未登录"), "{s}");
    assert!(s.contains("允许的工具：无"), "{s}");
    assert!(s.contains("给：captain"), "{s}");
}

#[test]
fn login_is_for_the_selected_connector() {
    let mut p = Page::default();
    p.set(vec![conn("a", "connected"), conn("b", "needs_login")]);
    assert_eq!(p.key(&key('l')), Act::Login("a".into()));
    p.key(&code(KeyCode::Down));
    assert_eq!(p.key(&code(KeyCode::Enter)), Act::Login("b".into()));
    assert_eq!(p.key(&key('q')), Act::Quit);
}

#[test]
fn a_started_sign_in_shows_the_address_until_connected() {
    let mut p = Page::default();
    p.set(vec![conn("a", "needs_login")]);
    p.login = Some((
        "a".into(),
        "https://auth.example.com/authorize?state=s".into(),
    ));
    let s = screen(80, 16, |f| p.draw(f));
    assert!(
        s.contains("https://auth.example.com/authorize?state=s"),
        "{s}"
    );
    assert!(s.contains("按 p"), "{s}");
    p.set(vec![conn("a", "connected")]);
    assert_eq!(p.login, None);
    assert_eq!(p.notice, Some(("a 已连接".into(), false)));
}

#[test]
fn paste_types_and_completes() {
    let mut p = Page::default();
    p.set(vec![conn("a", "needs_login")]);
    assert_eq!(p.key(&key('p')), Act::None);
    // Inside the line, q is a letter, not quit.
    assert_eq!(p.key(&key('q')), Act::None);
    p.key(&code(KeyCode::Backspace));
    p.paste("http://127.0.0.1:1/oauth/callback?code=c&state=s\n");
    let s = screen(80, 12, |f| p.draw(f));
    assert!(
        s.contains("> http://127.0.0.1:1/oauth/callback?code=c&state=s█"),
        "{s}"
    );
    assert_eq!(
        p.key(&code(KeyCode::Enter)),
        Act::Complete("http://127.0.0.1:1/oauth/callback?code=c&state=s".into())
    );
    assert!(p.input.is_none());
    p.key(&key('p'));
    assert_eq!(p.key(&code(KeyCode::Enter)), Act::None);
    p.key(&code(KeyCode::Esc));
    assert!(p.input.is_none());
}

#[test]
fn empty_says_how_to_add() {
    let p = Page::default();
    assert!(screen(80, 6, |f| p.draw(f)).contains("还没有连接器"));
}
