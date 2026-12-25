use std::collections::HashSet;

use super::calls::{Action, action};
use super::*;
use crate::views::task::fixtures::{get, tree, with_run};

fn items(d: &Data, id: &str) -> Vec<Item> {
    entries(d, get(d, id)).into_iter().map(|e| e.item).collect()
}

#[test]
fn keys_are_unique_in_every_menu() {
    let mut d = tree();
    with_run(&mut d, "t_3", "r_1", "opus");
    d.nodes[1].intent = "done".into();
    d.nodes[2].phase = "draft".into();
    for n in &d.nodes {
        let es = entries(&d, n);
        let keys: HashSet<char> = es.iter().map(|e| e.item.key()).collect();
        assert_eq!(keys.len(), es.len(), "{}", n.id);
        let ids: HashSet<&str> = es.iter().map(|e| e.item.id()).collect();
        assert_eq!(ids.len(), es.len(), "{}", n.id);
        assert!(es.iter().all(|e| e.item.key().is_ascii_lowercase()));
    }
}

#[test]
fn start_or_stop_by_live_run_and_reopen_when_closed() {
    let mut d = tree();
    let idle = items(&d, "t_3");
    assert_eq!(idle.first(), Some(&Item::Start));
    assert!(idle.contains(&Item::Done) && idle.contains(&Item::Cancel));
    assert!(!idle.contains(&Item::Reopen));
    with_run(&mut d, "t_3", "r_1", "opus");
    assert_eq!(items(&d, "t_3").first(), Some(&Item::Stop));
    // An interrupted run has ended: Start again, not Stop.
    if let Some(r) = d.runs.get_mut("r_1") {
        r.state = "interrupted".into();
    }
    assert_eq!(items(&d, "t_3").first(), Some(&Item::Start));
    d.nodes[3].intent = "done".into();
    let done = items(&d, "t_3");
    assert!(!done.contains(&Item::Start) && !done.contains(&Item::Done));
    assert!(done.contains(&Item::Reopen));
    d.nodes[3].intent = "cancelled".into();
    assert_eq!(by_key(&d, get(&d, "t_3"), 'v'), None);
    d.nodes[3].intent = "blocked".into();
    let paused = items(&d, "t_3");
    assert!(!paused.contains(&Item::Blocked));
    // #663: what pauses a tree must be able to resume it too.
    assert!(paused.contains(&Item::Resume), "{paused:?}");
    assert!(!paused.contains(&Item::Start) && !paused.contains(&Item::Reopen));
    assert!(paused.contains(&Item::Done) && paused.contains(&Item::Cancel));
}

#[test]
fn a_task_being_archived_is_not_started_stopped_or_archived_again() {
    let mut d = tree();
    with_run(&mut d, "t_4", "r_1", "opus");
    d.nodes[3].intent = "blocked".into();
    d.archiving.insert("t_1".into());
    let off = |id: &str| -> Vec<Item> {
        let grey = |e: &Entry| e.disabled == Some("正在归档");
        let all = entries(&d, get(&d, id)).into_iter();
        all.filter(grey).map(|e| e.item).collect()
    };
    assert_eq!(off("t_1"), [Item::Start, Item::Archive, Item::Delete]);
    // What is under it goes with it.
    assert_eq!(off("t_4"), [Item::Stop, Item::Archive, Item::Delete]);
    assert_eq!(off("t_3"), [Item::Resume, Item::Archive, Item::Delete]);
}

#[test]
fn a_tree_is_started_with_a_leader_and_a_paused_one_goes_on() {
    let mut d = tree();
    let calls = |d: &Data, id: &str, item| match action(d, get(d, id), item) {
        Action::Calls(c) => c.into_iter().map(|c| (c.method, c.params)).collect(),
        _ => Vec::new(),
    };
    let role = |v: &serde_json::Value| v["role"].clone();
    assert_eq!(role(&calls(&d, "t_1", Item::Start)[0].1), "leader");
    assert!(role(&calls(&d, "t_3", Item::Start)[0].1).is_null());
    d.nodes[0].intent = "blocked".into();
    let got = calls(&d, "t_1", Item::Resume);
    assert_eq!(got.len(), 1, "the scheduler starts its agents");
    assert_eq!(got[0].0, "task.update");
    assert_eq!(got[0].1["patch"]["intent"], "todo");
    // Started by hand, its agent does not come back by itself; one that never ran waits its turn.
    with_run(&mut d, "t_3", "r_1", "opus");
    d.nodes[3].intent = "blocked".into();
    d.runs.values_mut().for_each(|r| r.state = "killed".into());
    let got = calls(&d, "t_3", Item::Resume);
    let methods: Vec<_> = got.iter().map(|c| c.0).collect();
    assert_eq!(methods, ["task.update", "run.start"]);
    // It set the task blocked itself and waits for a word.
    d.runs.values_mut().for_each(|r| r.state = "idle".into());
    let got = calls(&d, "t_3", Item::Resume);
    let methods: Vec<_> = got.iter().map(|c| c.0).collect();
    assert_eq!(methods, ["task.update", "run.send"]);
    d.nodes[3].current_run_id = None;
    assert_eq!(calls(&d, "t_3", Item::Resume).len(), 1);
    d.nodes[3].intent = "todo".into();
    // Between the two: its subtasks do the work, and it has no leader of its own.
    assert_eq!(by_key(&d, get(&d, "t_2"), 's'), None);
    assert_eq!(by_key(&d, get(&d, "t_2"), 'r'), None);
    d.nodes[2].intent = "done".into();
    assert_eq!(by_key(&d, get(&d, "t_2"), 's'), Some(Item::Start));
}

#[test]
fn a_draft_hides_what_needs_an_approved_plan() {
    let mut d = tree();
    d.nodes[3].phase = "draft".into();
    let got = items(&d, "t_3");
    for hidden in [
        Item::Start,
        Item::Rerun,
        Item::Verify,
        Item::Eval,
        Item::Done,
    ] {
        assert!(!got.contains(&hidden), "{hidden:?}");
    }
    assert!(got.contains(&Item::Edit) && got.contains(&Item::Delete));
}

#[test]
fn eval_is_greyed_on_a_parent_and_its_key_does_nothing() {
    let d = tree();
    let parent = entries(&d, get(&d, "t_1"));
    let eval = parent.iter().find(|e| e.item == Item::Eval);
    assert!(eval.is_some_and(|e| e.disabled.is_some()));
    assert_eq!(by_key(&d, get(&d, "t_1"), 'p'), None);
    assert_eq!(by_key(&d, get(&d, "t_3"), 'p'), Some(Item::Eval));
}

#[test]
fn groups_run_in_order_and_danger_is_last() {
    let d = tree();
    let es = entries(&d, get(&d, "t_3"));
    let groups: Vec<u8> = es.iter().map(|e| e.item.group()).collect();
    assert!(groups.windows(2).all(|w| w[0] <= w[1]), "{groups:?}");
    assert_eq!(es.last().map(|e| e.item), Some(Item::Delete));
}

#[test]
fn browser_entry_is_on_w_and_left_for_drafts() {
    let mut d = tree();
    assert_eq!(by_key(&d, get(&d, "t_1"), 'w'), Some(Item::Browser));
    d.nodes[3].phase = "draft".into();
    assert!(items(&d, "t_3").contains(&Item::Browser));
    assert_eq!(Item::from_id("browser"), Some(Item::Browser));
}

#[test]
fn editor_entry_is_on_i_for_every_task_drafts_included() {
    let mut d = tree();
    assert_eq!(by_key(&d, get(&d, "t_1"), 'i'), Some(Item::Editor));
    d.nodes[3].phase = "draft".into();
    d.nodes[1].intent = "done".into();
    assert!(items(&d, "t_3").contains(&Item::Editor));
    assert!(items(&d, "t_2").contains(&Item::Editor));
    assert_eq!(Item::from_id("editor"), Some(Item::Editor));
    assert_eq!(action(&d, get(&d, "t_3"), Item::Editor), Action::OpenEditor);
}

#[test]
fn move_and_dep_are_greyed_when_the_picker_would_have_nothing_to_pick() {
    // #670: a lone top-level task listed only itself.
    let mut d = tree();
    d.nodes.retain(|n| n.id == "t_1");
    let lone = entries(&d, get(&d, "t_1"));
    for item in [Item::Move, Item::Dep] {
        let e = lone.iter().find(|e| e.item == item);
        assert!(e.is_some_and(|e| e.disabled.is_some()), "{item:?}");
    }
    assert_eq!(by_key(&d, get(&d, "t_1"), 'm'), None);
    // A subtask has its siblings and parents to choose from.
    let d = tree();
    assert_eq!(by_key(&d, get(&d, "t_3"), 'm'), Some(Item::Move));
    assert_eq!(by_key(&d, get(&d, "t_3"), 'l'), Some(Item::Dep));
}

#[test]
fn marking_a_task_done_names_the_subtasks_that_end_unfinished() {
    let mut d = tree();
    let ask = |d: &Data| super::calls::confirm(d, get(d, "t_1"), Item::Done).map(|c| c.text);
    let open = subtree(&d, "t_1").len() - 1;
    for n in &mut d.nodes {
        n.phase = "approved".into();
        n.intent = "todo".into();
    }
    assert!(ask(&d).unwrap().contains(&format!("还有 {open} 个子任务")));
    // A draft nobody started was never part of it.
    let kid = subtree(&d, "t_1").last().unwrap().id.clone();
    let at = d.nodes.iter().position(|n| n.id == kid).unwrap();
    d.nodes[at].phase = "draft".into();
    assert!(ask(&d).unwrap().contains(&format!("还有 {} 个", open - 1)));
    for n in &mut d.nodes {
        n.intent = "done".into();
    }
    assert_eq!(ask(&d), None);
}

#[test]
fn verifying_before_the_subtasks_are_done_says_that_it_finishes_nothing() {
    let mut d = tree();
    for n in &mut d.nodes {
        n.phase = "approved".into();
        n.intent = "todo".into();
    }
    let ask = |d: &Data, id: &str| super::calls::confirm(d, get(d, id), Item::Verify);
    assert!(ask(&d, "t_1").unwrap().text.contains("不会变成完成"));
    assert_eq!(ask(&d, "t_3"), None, "it has no subtasks");
}

#[test]
fn stopping_during_a_check_says_that_the_check_goes_on() {
    let mut d = tree();
    with_run(&mut d, "t_3", "r_1", "opus");
    let said = |d: &Data| {
        let n = get(d, "t_3");
        let Action::Calls(c) = action(d, n, Item::Stop) else {
            panic!("no call");
        };
        (
            super::calls::confirm(d, n, Item::Stop).unwrap().text,
            c[0].ok.clone(),
        )
    };
    let (asks, ok) = said(&d);
    assert!(!asks.contains("验收") && !ok.contains("验收"));
    d.nodes[3].intent = "verify".into();
    let (asks, ok) = said(&d);
    assert!(asks.contains("验收会继续") && ok.contains("验收继续"));
}
