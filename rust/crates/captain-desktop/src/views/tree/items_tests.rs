use serde_json::json;

use super::*;

pub(crate) fn data() -> Data {
    let nodes = serde_json::from_value(json!([
        {"id": "t_1", "title": "网络重试", "parentId": null, "displayState": "running",
         "childCount": 2, "badges": {"done": 1, "total": 2, "costUsd": 0.25,
         "costIsEstimate": true, "running": 1, "failed": 0, "asksForUser": 0, "ownCostUsd": 0.0}},
        {"id": "t_2", "title": "退避", "parentId": "t_1", "displayState": "done",
         "verdict": {"stage": "agent", "result": "pass", "passed": 2, "total": 2},
         "model": "sonnet"},
        {"id": "t_3", "title": "测试", "parentId": "t_1", "displayState": "running"},
        {"id": "t_4", "title": "旧的", "parentId": "t_1", "displayState": "done",
         "archivedAt": "2026-12-19T00:00:00Z"},
        {"id": "t_5", "title": "另一棵", "displayState": "draft", "someNewField": 1},
    ]))
    .unwrap();
    let deps = serde_json::from_value(json!([
        {"blockerId": "t_2", "blockedId": "t_3"}, {"blockerId": "t_9", "blockedId": "t_3"},
    ]))
    .unwrap();
    Data {
        nodes,
        deps,
        ..Data::default()
    }
}

fn open(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

fn ids(items: &[Item]) -> Vec<&str> {
    items.iter().map(|i| i.id.as_str()).collect()
}

#[test]
fn a_tree_shows_its_parts_without_archived_ones() {
    let d = data();
    let it = items(&d, "t_1", &open(&[]));
    assert_eq!(ids(&it), ["t_1", "t_2", "t_3"]);
    assert_eq!((it[0].parent, it[1].parent), (None, Some(0)));
    assert_eq!(
        (it[0].meta.as_str(), it[1].meta.as_str()),
        ("~$0.25", "sonnet")
    );
    // One sentence each, without the count and the check's score.
    assert_eq!(it[0].says.as_deref(), Some("正在做「测试」"));
    assert_eq!(it[1].says, None);
    assert_eq!(it[2].says.as_deref(), Some("进行中"));
    assert_eq!(it[1].status, Status::Done);
    // Only waits between shown items survive.
    assert_eq!(waits(&d, &it), [(1, 2)]);
    assert!(items(&d, "t_404", &open(&[])).is_empty());
}

/// Main task m with a (a1, a2) and b (b1); a2 waits on b1; a1 asks something.
fn nested() -> Data {
    let mut d = Data {
        nodes: serde_json::from_value(json!([
            {"id": "m"}, {"id": "a", "parentId": "m"}, {"id": "a1", "parentId": "a", "title": "问老师"},
            {"id": "a2", "parentId": "a"}, {"id": "b", "parentId": "m"}, {"id": "b1", "parentId": "b"},
        ]))
        .unwrap(),
        deps: serde_json::from_value(json!([{"blockerId": "b1", "blockedId": "a2"}])).unwrap(),
        ..Data::default()
    };
    d.loose_asks = serde_json::from_value(json!([
        {"id": "q", "taskId": "a1", "state": "open", "kind": "question"}
    ]))
    .unwrap();
    d
}

#[test]
fn a_task_opens_in_place_and_says_what_waits_inside() {
    let d = nested();
    let shut = items(&d, "m", &open(&[]));
    assert_eq!(ids(&shut), ["m", "a", "b"]);
    assert_eq!(
        (shut[1].kids, shut[1].says.as_deref()),
        (2, Some("「问老师」等你处理"))
    );
    // As in the sidebar, the main task says so, too.
    assert_eq!(shut[0].says, shut[1].says);
    assert_eq!(shut[2].says.as_deref(), Some("还没开始"));
    assert_eq!(
        (shut[0].status, shut[1].status),
        (Status::NeedsYou, Status::NeedsYou)
    );
    let it = items(&d, "m", &open(&["a", "m"]));
    assert_eq!(ids(&it), ["m", "a", "a1", "a2", "b"]);
    assert!(it[1].open && !it[0].open);
    // The one that asks waits itself.
    assert_eq!(it[2].status, Status::NeedsYou);
    assert_eq!(it[2].says.as_deref(), Some("等你处理 · 回答问题"));
    // b1 is inside b, which stands for it until it is open; both shut, it is between the two.
    assert_eq!(waits(&d, &it), [(4, 3)]);
    assert_eq!(waits(&d, &shut), [(2, 1)]);
    let all = items(&d, "m", &open(&["a", "b"]));
    assert_eq!(ids(&all), ["m", "a", "a1", "a2", "b", "b1"]);
    assert_eq!(waits(&d, &all), [(5, 3)]);
    // All of a waits for b anyway: that says it.
    let mut both = d.clone();
    let part = serde_json::from_value(json!({"blockerId": "b", "blockedId": "a"}));
    both.deps.push(part.unwrap());
    assert_eq!(waits(&both, &all), [(4, 1)]);
    // One task waits for the whole of an open part: its lines leave no room beside it.
    both.deps = serde_json::from_value(json!([{"blockerId": "b", "blockedId": "a2"}])).unwrap();
    assert_eq!(waits(&both, &all), [(4, 1)]);
    assert_eq!(chain(&d, "a2"), ["a"]);
    assert!(chain(&d, "a").is_empty() && chain(&d, "m").is_empty());
    assert_eq!(nests(&d, "m"), ["a", "b"]);
}

#[test]
fn a_parent_loop_in_bad_data_still_ends() {
    let d = Data {
        nodes: serde_json::from_value(json!([
            {"id": "b", "parentId": "c"}, {"id": "c", "parentId": "b"},
        ]))
        .unwrap(),
        deps: serde_json::from_value(json!([{"blockerId": "b", "blockedId": "c"}])).unwrap(),
        ..Data::default()
    };
    let it = items(&d, "b", &open(&["b", "c"]));
    assert_eq!(it.len(), 2);
    let _ = (waits(&d, &it), chain(&d, "b"));
    assert_eq!(nests(&d, "b"), ["c"]);
}

#[test]
fn a_task_between_two_subtasks_is_under_way() {
    let mut d = nested();
    d.loose_asks.clear();
    // The one after b1, which starts by itself.
    d.nodes
        .push(serde_json::from_value(json!({"id": "b2", "parentId": "b"})).unwrap());
    for n in &mut d.nodes {
        let parent = ["m", "a", "b"].contains(&n.id.as_str());
        n.display_state = if parent { "todo" } else { "ready" }.into();
    }
    d.nodes[5].display_state = "done".into();
    let status = |id: &str| {
        let it = items(&d, "m", &open(&["b"]));
        it.iter().find(|i| i.id == id).map(|i| i.status)
    };
    assert_eq!(status("m"), Some(Status::Running));
    assert_eq!(status("b"), Some(Status::Running));
    assert_eq!(status("a"), Some(Status::Todo));
}

/// Its leader is there and sits at its prompt, and the first subtasks start in a moment.
#[test]
fn a_plan_just_approved_says_that_it_is_about_to_start() {
    use crate::views::task::fixtures::{tree, with_run};
    let mut d = tree();
    with_run(&mut d, "t_1", "r_l", "opus");
    if let Some(r) = d.runs.get_mut("r_l") {
        (r.role, r.state) = ("leader".into(), "idle".into());
    }
    for n in &mut d.nodes {
        n.child_count = u32::from(n.id == "t_1" || n.id == "t_2");
        n.display_state = match n.id.as_str() {
            "t_1" => "running",
            "t_2" => "todo",
            _ => "ready",
        }
        .into();
    }
    let it = items(&d, "t_1", &open(&[]));
    assert_eq!(it[0].status, Status::Idle);
    assert_eq!(it[0].says.as_deref(), Some("等着开始"));
}

/// Luke's card of 12/25: checked once and sent back, so that 4/5 stood beside the old check's 1/3.
#[test]
fn a_group_names_the_subtasks_at_work() {
    let mut d = nested();
    d.loose_asks.clear();
    let says = |d: &Data| items(d, "m", &open(&[]))[1].says.clone();
    let mut set = |a1: &str, a2: &str| {
        for n in &mut d.nodes {
            let state = match n.id.as_str() {
                "m" | "a" => "running",
                "a1" => a1,
                "a2" => a2,
                _ => "todo",
            };
            n.display_state = state.into();
            if n.id == "a" {
                n.verdict = serde_json::from_value(json!(
                    {"stage": "agent", "result": "partial", "passed": 1, "total": 3}
                ))
                .unwrap();
            }
        }
        d.nodes[3].title = "排版".into();
        says(&d)
    };
    let said = |s: &str| Some(s.to_owned());
    assert_eq!(set("done", "running"), said("正在做「排版」"));
    assert_eq!(
        set("running", "running"),
        said("正在做「问老师」和另外 1 个")
    );
    assert_eq!(set("verify", "running"), said("正在做「排版」和另外 1 个"));
    assert_eq!(set("verify", "todo"), said("正在验收「问老师」"));
    // Between two steps nothing can be named.
    assert_eq!(set("done", "done"), said("进行中"));
}

/// Quoll sized the task with sonnet, then the person chose Codex for the work in the settings.
#[test]
fn a_card_names_the_model_that_did_the_work() {
    let mut d = nested();
    let run = |role: &str| {
        serde_json::from_value(json!({"id": "r", "taskId": "a1", "role": role, "model": "codex"}))
            .unwrap()
    };
    d.nodes[2].model = Some("sonnet".into());
    let meta = |d: &Data| items(d, "a", &open(&[]))[1].meta.clone();
    assert_eq!(meta(&d), "sonnet");
    d.nodes[2].current_run_id = Some("r".into());
    d.runs.insert("r".into(), run("worker"));
    assert_eq!(meta(&d), "codex");
    d.runs.insert("r".into(), run("verifier"));
    assert_eq!(meta(&d), "sonnet");
}
