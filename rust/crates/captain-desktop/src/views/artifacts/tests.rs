//! The 成品 shelf's list from `artifact.list`.

use serde_json::{Value, json};

use super::model::{Open, matches, open_of, outputs, parse_list, refresh_on};
use crate::ui::paths::Made;

fn art(n: u8, kind: &str, r: &str, title: Option<&str>) -> Value {
    json!({"id": format!("af_{n:032x}"), "taskId": "t_1", "kind": kind, "ref": r, "title": title,
        "state": "final", "createdBy": "captain", "createdAt": format!("2026-12-0{n}T00:00:00Z")})
}

#[test]
fn the_shelf_is_newest_first_and_drops_wiki_pages() {
    let items = parse_list(json!({"items": [
        art(1, "pr", "https://github.com/o/r/pull/7", Some("加缓存")),
        art(2, "wiki", "w_1", Some("缓存决定")),
        art(3, "report", "/tmp/week.md", None),
        art(4, "evidence", "14 条全过", Some("接口测试")),
    ]}))
    .unwrap_or_default();
    let items = outputs(items);
    let names: Vec<_> = items.iter().map(|a| (a.kind_label(), a.name())).collect();
    assert_eq!(
        names,
        [
            ("证据", "接口测试"),
            ("报告", "/tmp/week.md"),
            ("PR", "加缓存")
        ]
    );
    let opens: Vec<_> = items.iter().map(open_of).collect();
    assert_eq!(
        opens,
        [
            Open::Text("14 条全过".into()),
            Open::File(Made {
                path: "/tmp/week.md".into(),
                task_id: "t_1".into()
            }),
            Open::Url("https://github.com/o/r/pull/7".into()),
        ]
    );
    let found = |words| {
        let hits = items.iter().filter(|a| matches(a, "写周报", words));
        hits.count()
    };
    assert_eq!(found(""), 3);
    assert_eq!(found("pr 缓存"), 1);
    assert_eq!(found("周报"), 3, "its task's title counts");
    assert_eq!(found("PULL/7"), 1);
    assert_eq!(found("没有"), 0);
}

#[test]
fn a_reply_that_does_not_fit_is_refused() {
    assert!(parse_list(json!({"items": 1})).is_err());
    assert!(refresh_on("artifact.added") && !refresh_on("task.updated"));
}
