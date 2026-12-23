use serde_json::{Value, json};

use crate::views::Call;

use super::model::{
    Kind, Target, author_label, link_groups, list_call, list_items, search_items, shown,
    superseded_banner,
};

const W1: &str = "w_00000000000000000000000000000001";
const W2: &str = "w_00000000000000000000000000000002";
const T1: &str = "t_00000000000000000000000000000001";

fn page(id: &str, title: &str, state: &str, updated: &str) -> Value {
    json!({"id": id, "slug": title, "title": title, "kind": "decision", "state": state,
        "supersededBy": if state == "superseded" { json!(W2) } else { Value::Null },
        "supersededReason": if state == "superseded" { json!("改用 SQLite") } else { Value::Null },
        "author": "run:r_00000000000000000000000000000001", "labels": [],
        "createdAt": "2026-12-19T00:00:00Z", "updatedAt": updated, "version": 3})
}

#[test]
fn list_puts_current_pages_first_newest_change_first() {
    let items = list_items(json!({"items": [
        page(W1, "旧决定", "superseded", "2026-12-20T09:00:00Z"),
        page(W2, "新决定", "current", "2026-12-19T09:00:00Z"),
        page("w_00000000000000000000000000000003", "最新", "current", "2026-12-20T01:00:00Z"),
    ]}))
    .unwrap_or_default();
    let titles: Vec<&str> = items.iter().map(|i| i.page.title.as_str()).collect();
    assert_eq!(titles, ["最新", "新决定", "旧决定"]);
    assert!(items[2].page.superseded());
    assert_eq!(items[0].page.kind.label(), "决定");
    assert_eq!(author_label(&items[0].page.author), "agent");
}

#[test]
fn search_keeps_rank_and_snippets() {
    let items = search_items(json!({"items": [
        {"page": page(W2, "新决定", "current", "2026-12-19T09:00:00Z"), "snippet": "用 [SQLite] 存"},
    ]}))
    .unwrap_or_default();
    assert_eq!(items[0].snippet.as_deref(), Some("用 SQLite 存"));
}

#[test]
fn a_snippet_is_one_line_of_words() {
    let items = search_items(json!({"items": [
        {"page": page(W2, "比较", "current", "2026-12-19T09:00:00Z"),
         "snippet": "## 三家的[价格]\n\n**问题** 用 `cargo`？\n\n```text\nA  0.008\n```\n- 含 macOS\n-1 到 5"},
    ]}))
    .unwrap_or_default();
    assert_eq!(
        items[0].snippet.as_deref(),
        Some("三家的价格 问题 用 cargo？ A  0.008 含 macOS -1 到 5")
    );
}

#[test]
fn a_query_searches_otherwise_lists_by_kind() {
    assert_eq!(
        list_call(" 数据库 ", None),
        Call::new("wiki.search", json!({"query": "数据库"}))
    );
    assert_eq!(
        list_call("", Some(Kind::Spec)),
        Call::new("wiki.list", json!({"kind": "spec"}))
    );
    assert_eq!(list_call("  ", None), Call::new("wiki.list", json!({})));
}

#[test]
fn a_page_shows_its_links_both_ways_and_why_it_was_superseded() {
    let mut p = page(W1, "旧决定", "superseded", "2026-12-20T09:00:00Z");
    p["body"] = json!("# 旧\n内容");
    let s = shown(json!({"page": p, "links": [
        {"direction": "out", "role": "source", "kind": "task", "id": T1, "title": "选数据库",
         "state": "done", "deleted": false},
        {"direction": "in", "role": "uses", "kind": "task", "id": "t_00000000000000000000000000000009",
         "title": "旧任务", "state": null, "deleted": true},
        {"direction": "in", "role": "supersedes", "kind": "wiki", "id": W2, "title": "新决定",
         "state": "current", "deleted": false},
    ]}))
    .unwrap_or_default();
    let groups = link_groups(&s.links);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, "任务");
    assert_eq!(groups[0].1[0].target, Target::Task(T1.into()));
    assert_eq!(groups[0].1[0].role, "这页的来源");
    assert_eq!(groups[0].1[1].role, "用到这页");
    assert_eq!(groups[1].1[0].role, "取代了这页");
    assert_eq!(groups[0].1[1].label, "已删除的任务（旧任务）");
    assert_eq!(groups[0].1[1].target, Target::Gone);
    assert_eq!(groups[1].1[0].target, Target::Wiki(W2.into()));
    assert_eq!(
        superseded_banner(&s.page.summary),
        Some(("这页已被取代：改用 SQLite".into(), Some(W2.into())))
    );
}

#[test]
fn old_decision_bodies_lose_their_ids() {
    let old = "**Question** (run:r_01, a_02):\n\nWhich DB?\n\n**Answer** (user, 2026-12-20T00:00:00Z):\n\nSQLite";
    assert_eq!(
        super::model::readable_body(old),
        "**问题**\n\nWhich DB?\n\n**回答**\n\nSQLite"
    );
    assert_eq!(super::model::readable_body("plain\ntext"), "plain\ntext");
}

#[test]
fn a_body_that_opens_with_the_title_does_not_say_it_twice() {
    let page = |body: &str| super::model::Page {
        summary: super::model::Summary {
            title: "导出格式".into(),
            ..Default::default()
        },
        body: body.into(),
    };
    let shown = |body| super::model::body_under_title(&page(body));
    assert_eq!(shown("# 导出格式\n\n先给 CSV"), "先给 CSV");
    assert_eq!(shown("# 导出格式 二\n先给"), "# 导出格式 二\n先给");
    assert_eq!(shown("先给 CSV"), "先给 CSV");
}

#[test]
fn kinds_speak_english_when_asked() {
    crate::ui::language::set_for_this_thread(Some(true));
    assert_eq!(Kind::Spec.label(), "Spec");
    crate::ui::language::set_for_this_thread(Some(false));
    assert_eq!(Kind::Spec.label(), "规格");
    crate::ui::language::set_for_this_thread(None);
}
