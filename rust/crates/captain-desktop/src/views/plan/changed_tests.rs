#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::data::fixtures::node;
use super::super::data::{Plan, PlanDoc, ReviewAsk};
use super::*;

fn plan(prose: &str) -> PlanData {
    PlanData {
        root_id: "t".into(),
        nodes: vec![
            node("t", None, "登录"),
            node("a", Some("t"), "后端"),
            node("b", Some("t"), "前端"),
        ],
        doc: Some(PlanDoc {
            plan: Some(Plan {
                mockup: None,
                prose: prose.into(),
                version: 4,
                parts: None,
            }),
            ..PlanDoc::default()
        }),
        reviews: vec![ReviewAsk {
            id: "r1".into(),
            ..ReviewAsk::default()
        }],
        loaded: true,
        ..PlanData::default()
    }
}

fn hands(id: &str, own: u64, others: u64) -> HashMap<String, Hands> {
    HashMap::from([(id.to_owned(), Hands { own, others })])
}

fn whats(c: &[Change]) -> Vec<&str> {
    c.iter().map(|c| c.what.as_str()).collect()
}

#[test]
fn a_rewritten_text_shows_its_lines() {
    let d = plan("先做后端\n\n重试三次\n再报错");
    let read = Read::of(&d, &HashMap::new()).unwrap();
    assert!(read.changes(&d, &HashMap::new()).is_empty());
    let now = plan("把数据库删掉\n\n先做后端\n\n重试五次\n再报错");
    let c = read.changes(&now, &hands("t", 0, 1));
    assert_eq!(whats(&c), ["计划正文"]);
    let want = [
        (Mark::Added, "把数据库删掉"),
        (Mark::Removed, "重试三次"),
        (Mark::Added, "重试五次"),
    ];
    assert_eq!(c[0].lines, want.map(|(m, l)| (m, l.to_owned())));
}

#[test]
fn every_kind_of_change_to_the_tasks_is_named() {
    let d = plan("x");
    let read = Read::of(&d, &HashMap::new()).unwrap();
    let mut now = d.clone();
    now.nodes[1].brief = "把数据库删掉".into();
    now.nodes[1].model = Some("haiku".into());
    now.nodes.remove(2);
    now.nodes.push(node("c", Some("a"), "新的"));
    let c = read.changes(&now, &HashMap::new());
    assert_eq!(whats(&c), ["「后端」", "加了「新的」", "去掉了「前端」"]);
    assert_eq!(
        c[0].lines,
        [
            (Mark::Removed, "b".to_owned()),
            (Mark::Added, "把数据库删掉".to_owned()),
            (Mark::Note, "模型：默认 → haiku".to_owned())
        ]
    );
    let mut now = d.clone();
    now.deps.push(Dep {
        blocker_id: "a".into(),
        blocked_id: "b".into(),
    });
    let c = read.changes(&now, &HashMap::new());
    assert_eq!(
        c[0].lines,
        [(Mark::Added, "「前端」等「后端」做完".to_owned())]
    );
}

/// The page does not show them, so there would be nothing to see for "changed" (12/25).
#[test]
fn details_for_the_agent_only_say_that_they_changed() {
    let mut d = plan("x");
    d.nodes[1].brief = "能登录\n\n## For the agent\n用 `scrypt`".into();
    let read = Read::of(&d, &HashMap::new()).unwrap();
    let mut now = d.clone();
    now.nodes[1].brief = "能登录\n\n## For the agent\n用 `argon2`".into();
    let c = read.changes(&now, &HashMap::new());
    assert_eq!(c[0].lines.len(), 1);
    assert_eq!(c[0].lines[0].0, Mark::Note);
    assert!(!c[0].lines[0].1.contains("argon2"));
}

#[test]
fn the_persons_own_changes_are_no_news() {
    let mut d = plan("x");
    d.nodes.push(node("a1", Some("a"), "接口"));
    let read = Read::of(&d, &HashMap::new()).unwrap();
    let mut now = d.clone();
    now.nodes[1].brief = "改过".into();
    assert!(read.changes(&now, &hands("a", 1, 0)).is_empty());
    // Someone else had a hand in it too.
    assert_eq!(read.changes(&now, &hands("a", 1, 1)).len(), 1);
    // Deleting a task takes those under it along.
    now.nodes.retain(|n| !n.id.starts_with('a'));
    assert!(read.changes(&now, &hands("a", 1, 0)).is_empty());
    assert_eq!(read.changes(&now, &hands("a", 0, 1)).len(), 2);
}

#[test]
fn a_new_text_is_all_there_and_a_plan_handed_in_again_is_new() {
    let d = plan("");
    let read = Read::of(&d, &HashMap::new()).unwrap();
    let text: Vec<String> = (0..40).map(|i| format!("第 {i} 行")).collect();
    let mut now = plan(&text.join("\n"));
    let c = read.changes(&now, &HashMap::new());
    assert_eq!(c[0].lines.len(), 40);
    let read = Read::of(&now, &HashMap::new()).unwrap();
    assert!(read.is_for(&now));
    now.reviews[0].id = "r2".into();
    assert!(!read.is_for(&now));
}

#[test]
fn an_approval_names_what_is_on_the_page() {
    let mut d = plan("x");
    d.deps.push(Dep {
        blocker_id: "a".into(),
        blocked_id: "b".into(),
    });
    let s = seen(&d, "t");
    assert_eq!(s["planVersion"], 4);
    assert_eq!(s["tasks"].as_array().unwrap().len(), 3);
    assert_eq!(s["deps"][0], json!({"blockerId": "a", "blockedId": "b"}));
    // A subtask by itself: not its siblings, nor the text of the plan above it.
    let s = seen(&d, "a");
    assert!(s.get("planVersion").is_none());
    assert_eq!(s["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(s["deps"], json!([]));
}
