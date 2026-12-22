use serde_json::json;

use super::model::{Open, calls, groups, outputs_only, parse_list, refresh_on};
use crate::ui::paths::Made;
use crate::views::Call;
use crate::views::wiki::model::Summary;

const T1: &str = "t_00000000000000000000000000000001";
const T2: &str = "t_00000000000000000000000000000002";
const W1: &str = "w_00000000000000000000000000000001";
const W2: &str = "w_00000000000000000000000000000002";

fn art(
    id: u8,
    task: &str,
    kind: &str,
    r: &str,
    title: Option<&str>,
    state: &str,
) -> serde_json::Value {
    json!({"id": format!("af_{id:032x}"), "taskId": task, "kind": kind, "ref": r,
        "title": title, "state": state, "createdBy": "captain", "createdAt": "2026-12-20T00:00:00Z"})
}

#[test]
fn grouped_by_type_with_where_each_opens() {
    let items = parse_list(json!({"items": [
        art(1, T1, "pr", "https://github.com/o/r/pull/7", Some("加缓存"), "final"),
        art(2, T2, "evidence", "test/out.log", None, "draft"),
        art(3, T1, "wiki", W1, Some("缓存决定"), "final"),
        art(4, T1, "report", "https://example.com/r", None, "final"),
    ]}))
    .unwrap_or_default();
    let used = [
        Summary {
            id: W1.into(),
            title: "缓存决定".into(),
            ..Summary::default()
        },
        Summary {
            id: W2.into(),
            title: "编码规范".into(),
            ..Summary::default()
        },
    ];
    let title_of = |id: &str| (id == T2).then(|| "写测试".to_owned());
    let g = groups(T1, &items, &used, &title_of);
    let names: Vec<&str> = g.iter().map(|(n, _)| *n).collect();
    assert_eq!(names, ["Pull request", "计划、报告和文件", "Wiki", "证据"]);
    assert_eq!(
        g[0].1[0].open,
        Open::Url("https://github.com/o/r/pull/7".into())
    );
    assert_eq!(g[1].1[0].label, "https://example.com/r");
    assert_eq!(
        g[2].1.len(),
        2,
        "the used page already listed as an artifact is not repeated"
    );
    assert_eq!(g[2].1[1].notes, ["用到"]);
    assert_eq!(g[2].1[1].open, Open::Wiki(W2.into()));
    assert_eq!(g[3].1[0].notes, ["草稿", "写测试"]);
    assert_eq!(
        g[3].1[0].open,
        Open::File(Made {
            path: "test/out.log".into(),
            task_id: T2.into()
        })
    );
}

#[test]
fn reads_and_refresh_events() {
    let [a, w] = calls(T1);
    assert_eq!(a, Call::new("artifact.list", json!({"rootId": T1})));
    assert_eq!(w, Call::new("wiki.list", json!({"taskId": T1})));
    assert!(refresh_on("artifact.added") && refresh_on("wiki.linked"));
    assert!(!refresh_on("task.updated"));
}

#[test]
fn a_reply_that_does_not_fit_is_refused() {
    assert!(parse_list(json!({"items": 1})).is_err());
}

#[test]
fn the_outputs_shelf_drops_wiki_pages() {
    let items = parse_list(json!({"items": [
        art(1, T1, "pr", "https://github.com/o/r/pull/7", Some("加缓存"), "final"),
        art(3, T1, "wiki", W1, Some("缓存决定"), "final"),
    ]}))
    .unwrap_or_default();
    let kinds: Vec<_> = outputs_only(&items).into_iter().map(|a| a.kind).collect();
    assert_eq!(kinds, ["pr"]);
}
