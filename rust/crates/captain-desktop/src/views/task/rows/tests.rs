use super::*;
use crate::views::task::fixtures::{get, tree, with_run};

#[test]
fn meta_has_waits_progress_and_cost_only_when_set() {
    let mut d = tree();
    assert!(meta(&d, get(&d, "t_2"), true).is_empty());
    d.deps.push(crate::store::model::Dep {
        blocker_id: "t_3".into(),
        blocked_id: "t_2".into(),
        ..Default::default()
    });
    d.nodes[1].badges.done = 1;
    d.nodes[1].badges.total = 1;
    d.nodes[2].display_state = "done".into();
    d.nodes[1].badges.cost_usd = 0.5;
    assert_eq!(meta(&d, get(&d, "t_2"), true), ["⇠1", "1/1", "$0.50"]);
    assert_eq!(meta(&d, get(&d, "t_2"), false), ["⇠1", "1/1"]);
    // The task it waited for is over: it waits no more.
    d.nodes[3].intent = "done".into();
    assert_eq!(meta(&d, get(&d, "t_2"), false), ["1/1"]);
    // It waits for the merge, not only for the work.
    d.deps[0].until_merged = Some(true);
    assert_eq!(meta(&d, get(&d, "t_2"), false), ["⇠1", "1/1"]);
    d.deps[0].until_merged = Some(false);
    assert_eq!(meta(&d, get(&d, "t_2"), false), ["1/1"]);
}

#[test]
fn terminal_title_has_model_state_and_context_not_cost() {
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
        "任务t_3 · sonnet · 进行中 · 上下文 42%"
    );
    if let Some(r) = d.runs.get_mut("r_1") {
        r.taken_over = true;
    }
    assert_eq!(
        terminal_title(&d, get(&d, "t_3")),
        "任务t_3 · sonnet · 进行中 · 你已接管 · 上下文 42%"
    );
    if let Some(r) = d.runs.get_mut("r_1") {
        r.state = "exited".into();
        r.ctx_pct = None;
    }
    assert_eq!(
        terminal_title(&d, get(&d, "t_3")),
        "任务t_3 · sonnet · 已结束"
    );
}
