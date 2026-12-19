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
    assert!(s.contains("给：[x]1 captain"), "{s}");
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

#[test]
fn tools_edit_prefilled_and_can_be_emptied() {
    let mut p = Page::default();
    let mut c = conn("a", "connected");
    c.auto_approve = vec!["search".into(), "read".into()];
    p.set(vec![c]);
    p.key(&key('t'));
    let s = screen(100, 14, |f| p.draw(f));
    assert!(s.contains("> search, read█"), "{s}");
    p.key(&key(' '));
    p.paste("write，search");
    assert_eq!(
        p.key(&code(KeyCode::Enter)),
        Act::SetTools(
            "a".into(),
            vec!["search".into(), "read".into(), "write".into()]
        )
    );
    p.key(&key('t'));
    p.key(&KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(
        p.key(&code(KeyCode::Enter)),
        Act::SetTools("a".into(), Vec::new())
    );
}

#[test]
fn digits_toggle_roles() {
    let mut p = Page::default();
    p.set(vec![conn("a", "connected")]);
    assert!(screen(100, 10, |f| p.draw(f)).contains("[x]1 captain [ ]2 leader"));
    assert_eq!(
        p.key(&key('3')),
        Act::SetRoles("a".into(), vec!["captain".into(), "worker".into()])
    );
    assert_eq!(p.key(&key('1')), Act::SetRoles("a".into(), Vec::new()));
}

#[test]
fn add_asks_name_then_url() {
    let mut p = Page::default();
    p.key(&key('a'));
    p.paste("jira");
    assert_eq!(p.key(&code(KeyCode::Enter)), Act::None);
    assert!(screen(100, 10, |f| p.draw(f)).contains("jira 的 MCP 地址"));
    p.paste("https://mcp.example.com/mcp");
    assert_eq!(
        p.key(&code(KeyCode::Enter)),
        Act::Add {
            name: "jira".into(),
            url: "https://mcp.example.com/mcp".into()
        }
    );
}

#[test]
fn remove_needs_two_presses_in_a_row() {
    let mut p = Page::default();
    p.set(vec![conn("a", "connected"), conn("b", "connected")]);
    assert_eq!(p.key(&key('D')), Act::None);
    assert!(screen(100, 16, |f| p.draw(f)).contains("再按一次 D 移除 a"));
    assert_eq!(p.key(&key('D')), Act::Remove("a".into()));
    p.key(&key('D'));
    p.key(&code(KeyCode::Down));
    assert_eq!(p.key(&key('D')), Act::None);
    assert_eq!(p.key(&key('D')), Act::Remove("b".into()));
}

#[test]
fn an_added_connector_is_selected_once_listed() {
    let mut p = Page::default();
    p.set(vec![conn("a", "connected")]);
    p.focus = Some("b".into());
    p.set(vec![conn("a", "connected"), conn("b", "needs_login")]);
    assert_eq!(p.key(&key('l')), Act::Login("b".into()));
}

#[test]
fn the_sign_in_address_stays_visible_while_pasting() {
    let mut p = Page::default();
    p.set(vec![conn("a", "needs_login")]);
    p.login = Some((
        "a".into(),
        "https://auth.example.com/authorize?state=s".into(),
    ));
    p.key(&key('p'));
    let s = screen(100, 20, |f| p.draw(f));
    assert!(
        s.contains("https://auth.example.com/authorize?state=s"),
        "{s}"
    );
    assert!(s.contains("capi connector login a"), "{s}");
    assert!(s.contains("粘贴登录后浏览器跳到的地址"), "{s}");
}
