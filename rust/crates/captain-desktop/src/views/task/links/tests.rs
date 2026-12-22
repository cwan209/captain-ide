use serde_json::json;

use super::*;

fn made() -> Vec<Artifact> {
    parse(&json!({"items": [
        {"id": "af_1", "taskId": "t_1", "kind": "pr", "ref": "https://github.com/o/r/pull/7",
         "title": "Add login", "state": "final", "createdAt": "x", "createdBy": "captain"},
        {"id": "af_2", "taskId": "t_2", "kind": "evidence", "ref": "screens/a.png",
         "title": null, "state": "draft"},
        {"id": "af_3", "taskId": "t_1", "kind": "wiki", "ref": "w_1", "title": "Design",
         "state": "final"},
        {"id": "af_4", "taskId": "t_1", "kind": "plan", "ref": "PLAN.md", "title": "计划",
         "state": "final", "somethingNew": 1}
    ]}))
}

#[test]
fn groups_in_order_and_leaves_out_empty_ones() {
    let used: Vec<WikiPage> = parse(&json!({"items": [
        {"id": "w_1", "title": "Design", "state": "current"},
        {"id": "w_2", "title": "Old notes", "state": "superseded"}
    ]}));
    let title = |id: &str| (id == "t_2").then(|| "写测试".to_owned());
    let g = groups("t_1", &made(), &used, &title);
    let titles: Vec<&str> = g.iter().map(|x| x.title).collect();
    assert_eq!(titles, ["PR", "计划、报告和文件", "Wiki", "证据"]);
    let pr = &g[0].links[0];
    assert_eq!(pr.open, Open::Url("https://github.com/o/r/pull/7".into()));
    assert_eq!(pr.pr.as_deref(), Some("https://github.com/o/r/pull/7"));
    // A page the tree made is listed once; a page only used says so.
    let wiki: Vec<(&str, Option<&str>)> = g[2]
        .links
        .iter()
        .map(|l| (l.label.as_str(), l.note.as_deref()))
        .collect();
    assert_eq!(
        wiki,
        [("Design", None), ("Old notes", Some("用到 · 已被取代"))]
    );
    let ev = &g[3].links[0];
    assert_eq!(ev.label, "screens/a.png");
    assert_eq!(
        ev.open,
        Open::File(Made {
            path: "screens/a.png".into(),
            task_id: "t_2".into()
        })
    );
    assert_eq!(ev.note.as_deref(), Some("草稿 · 来自「写测试」"));
    assert!(groups("t_1", &[], &[], &title).is_empty());
    assert!(parse::<Artifact>(&json!({"nope": 1})).is_empty());
}

#[test]
fn pr_status_reads_in_words_and_only_stuck_is_red() {
    let look = |status: Value| json!({"found": true, "key": "o/r#7", "status": status});
    let ok = look(json!({"state": "OPEN", "draft": false, "checks": "SUCCESS",
        "review": "APPROVED", "mergeable": "MERGEABLE", "headSha": "abc"}));
    assert_eq!(
        pr_line(&ok),
        Some(("等 review · CI 过了 · 已批准".into(), Tone::Muted))
    );
    let bad = look(json!({"state": "OPEN", "draft": true, "checks": "FAILURE",
        "review": null, "mergeable": "CONFLICTING", "headSha": "abc"}));
    assert_eq!(
        pr_line(&bad),
        Some(("草稿 · CI 没过 · 有合并冲突".into(), Tone::NeedsYou))
    );
    let merged = look(json!({"state": "MERGED", "draft": false, "checks": null,
        "review": null, "mergeable": "UNKNOWN", "headSha": "abc"}));
    assert_eq!(pr_line(&merged), Some(("已合并".into(), Tone::Success)));
    let (untracked, tone) = pr_line(&json!({"found": false, "status": null})).expect("line");
    assert!(untracked.contains("刷新状态"), "{untracked}");
    assert_eq!(tone, Tone::Muted);
    assert_eq!(pr_line(&json!("garbage")), None);
    assert_eq!(
        pr_fetch("https://x/pull/1").params,
        json!({"pr": "https://x/pull/1"})
    );
    assert_eq!(fetches("t_1")[0].1, json!({"rootId": "t_1"}));
}

#[test]
fn a_file_a_task_made_opens_and_words_do_not() {
    let made: Vec<Artifact> = parse(&json!({"items": [
        {"id": "af_1", "taskId": "t_1", "kind": "report", "ref": "/w/Artifacts/x/story.md",
         "title": "story.md", "state": "final"},
        {"id": "af_2", "taskId": "t_1", "kind": "report", "ref": "story.md", "state": "final"},
        {"id": "af_3", "taskId": "t_2", "kind": "evidence", "ref": "test/out.log:3", "state": "final"},
        {"id": "af_4", "taskId": "t_2", "kind": "evidence", "ref": "40 tests passed", "state": "final"}
    ]}));
    let g = groups("t_1", &made, &[], &|_| None);
    let opens: Vec<&Open> = g.iter().flat_map(|g| &g.links).map(|l| &l.open).collect();
    let file = |path: &str, task: &str| {
        Open::File(Made {
            path: path.into(),
            task_id: task.into(),
        })
    };
    assert_eq!(
        opens,
        [
            &file("/w/Artifacts/x/story.md", "t_1"),
            &file("story.md", "t_1"),
            &file("test/out.log:3", "t_2"),
            &Open::None
        ]
    );
}
