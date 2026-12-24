use super::*;
use crate::views::task::fixtures::{dep, get, tree, with_run};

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

#[test]
fn what_a_cancelled_part_left_undone_holds_nothing_back() {
    let mut d = tree();
    d.nodes[3].parent_id = Some(d.nodes[2].id.clone());
    let x = dep(&d.nodes[3].id, &d.nodes[1].id);
    assert!(still_waits(&d, &x));
    d.nodes[2].intent = "cancelled".into();
    assert!(!still_waits(&d, &x));
}
