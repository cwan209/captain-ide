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
    d.nodes[3].intent = "blocked".into();
    let paused = items(&d, "t_3");
    assert!(!paused.contains(&Item::Blocked));
    // #663: the app pauses a tree with 标为卡住, so it must be able to resume it too.
    assert!(paused.contains(&Item::Reopen), "{paused:?}");
    assert!(paused.contains(&Item::Done) && paused.contains(&Item::Cancel));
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
