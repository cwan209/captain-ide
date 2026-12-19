use serde_json::json;

use super::*;
use crate::panel::task::testing::{code, key, screen};

fn items() -> Vec<Item> {
    vec![
        Item::of(
            &json!({"id": "w_1", "title": "缓存方案 v2", "kind": "design", "state": "current"}),
            None,
        ),
        Item::of(
            &json!({"id": "w_2", "title": "缓存方案", "kind": "design", "state": "superseded"}),
            Some("我们决定用[数据库]做缓存".into()),
        ),
    ]
}

#[test]
fn lists_pages_and_greys_superseded_ones() {
    let mut w = Wiki::default();
    w.set(items());
    let s = screen(60, 10, |f| w.draw(f));
    assert!(s.contains("Wiki (2)"), "{s}");
    assert!(s.contains("▸ design   缓存方案 v2"), "{s}");
    assert!(s.contains("缓存方案（已取代）"), "{s}");
    assert!(s.contains("我们决定用[数据库]做缓存"), "{s}");
    assert_eq!(w.key(&code(KeyCode::Down)), Act::None);
    assert_eq!(w.key(&code(KeyCode::Enter)), Act::Open("w_2".into()));
    assert_eq!(w.key(&key('e')), Act::Edit("w_2".into()));
    assert_eq!(w.key(&key('q')), Act::Quit);
}

#[test]
fn slash_types_a_query_and_esc_returns_to_the_list() {
    let mut w = Wiki::default();
    assert_eq!(w.key(&key('/')), Act::None);
    for c in "缓存".chars() {
        // While typing, q and e are text, not commands.
        assert_eq!(w.key(&key(c)), Act::None);
    }
    assert_eq!(w.key(&key('q')), Act::None);
    assert_eq!(w.key(&code(KeyCode::Backspace)), Act::None);
    assert!(screen(60, 6, |f| w.draw(f)).contains("搜索: 缓存▏"));
    assert_eq!(w.key(&code(KeyCode::Enter)), Act::Search("缓存".into()));
    assert_eq!(w.key(&code(KeyCode::Esc)), Act::List);
    assert!(w.query.is_empty());
    assert_eq!(w.key(&code(KeyCode::Esc)), Act::Quit);
}

#[test]
fn a_page_shows_its_banner_links_and_markdown() {
    let mut w = Wiki::default();
    w.open(json!({
        "page": {"id": "w_0000000000000000000000000000abcd", "title": "缓存方案", "kind": "design",
            "author": "user", "version": 3, "updatedAt": "2026-12-19T13:00:00.000Z",
            "state": "superseded", "supersededBy": "w_000000000000000000000000000000ff",
            "supersededReason": "压测后换 Postgres", "body": "## 为什么\n\n- 少一个服务\n"},
        "links": [{"direction": "out", "role": "source", "kind": "task", "id": "t_00000000000000000000000000001234",
            "title": "缓存层", "deleted": true}]
    }));
    let s = screen(70, 14, |f| w.draw(f));
    assert!(s.contains("已被 w_000000ff 取代：压测后换 Postgres"), "{s}");
    assert!(s.contains("来自 已删除的任务 t_00001234 缓存层"), "{s}");
    assert!(s.contains("为什么"), "{s}");
    assert!(s.contains("少一个服务"), "{s}");
    assert_eq!(
        w.key(&key('e')),
        Act::Edit("w_0000000000000000000000000000abcd".into())
    );
    assert_eq!(w.key(&key('q')), Act::None);
    assert!(w.page.is_none());
}

#[test]
fn a_body_repeating_the_title_drops_that_heading() {
    assert_eq!(without_title("# 调研\n\n正文", "调研"), "\n正文");
    assert_eq!(without_title("# 别的\n正文", "调研"), "# 别的\n正文");
    assert_eq!(without_title("# 调研", "调研"), "");
}
