use std::collections::HashSet;

use super::*;
use crate::views::task::fixtures::{get, tree, with_run};

#[test]
fn rows_are_depth_first_and_folding_hides_children() {
    let mut d = tree();
    d.deps.push(crate::store::model::Dep {
        blocker_id: "t_3".into(),
        blocked_id: "t_2".into(),
    });
    d.nodes[0].badges.done = 1;
    d.nodes[0].badges.total = 3;
    let open = rows(&d, "t_1", &HashSet::new());
    let ids: Vec<(&str, usize)> = open.iter().map(|r| (r.id.as_str(), r.depth)).collect();
    assert_eq!(ids, [("t_1", 0), ("t_2", 1), ("t_4", 2), ("t_3", 1)]);
    assert_eq!(open[0].progress, Some((1, 3)));
    assert_eq!(open[1].waits, 1);
    assert!(open[1].parent && !open[3].parent);
    let folded: HashSet<String> = ["t_2".to_owned()].into();
    let ids: Vec<String> = rows(&d, "t_1", &folded).into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["t_1", "t_2", "t_3"]);
    // Folding a leaf means nothing.
    let leaf: HashSet<String> = ["t_4".to_owned()].into();
    assert!(!rows(&d, "t_1", &leaf)[2].folded);
}

#[test]
fn archived_children_are_left_out() {
    let mut d = tree();
    d.nodes[3].archived_at = Some("2026-12-20T00:00:00Z".into());
    let ids: Vec<String> = rows(&d, "t_1", &HashSet::new())
        .into_iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(ids, ["t_1", "t_2", "t_4"]);
}

#[test]
fn arrows_step_and_stop_at_the_ends() {
    let d = tree();
    let r = rows(&d, "t_1", &HashSet::new());
    assert_eq!(step(&r, "t_1", 1).as_deref(), Some("t_2"));
    assert_eq!(step(&r, "t_1", -1).as_deref(), Some("t_1"));
    assert_eq!(step(&r, "t_3", 5).as_deref(), Some("t_3"));
}

#[test]
fn terminal_title_has_model_state_context_and_cost() {
    let mut d = tree();
    assert_eq!(terminal_title(&d, get(&d, "t_3")), "任务t_3 · 还没有运行");
    d.nodes[3].display_state = "running".into();
    d.nodes[3].badges.own_cost_usd = 0.25;
    with_run(&mut d, "t_3", "r_1", "sonnet");
    if let Some(r) = d.runs.get_mut("r_1") {
        r.ctx_pct = Some(41.6);
    }
    assert_eq!(
        terminal_title(&d, get(&d, "t_3")),
        "任务t_3 · sonnet · 进行中 · ctx 42% · $0.25"
    );
    if let Some(r) = d.runs.get_mut("r_1") {
        r.taken_over = true;
    }
    assert_eq!(
        terminal_title(&d, get(&d, "t_3")),
        "任务t_3 · sonnet · 进行中 · 你已接管 · ctx 42% · $0.25"
    );
    if let Some(r) = d.runs.get_mut("r_1") {
        r.state = "exited".into();
        r.ctx_pct = None;
    }
    assert_eq!(
        terminal_title(&d, get(&d, "t_3")),
        "任务t_3 · sonnet · 已结束 · $0.25"
    );
}
