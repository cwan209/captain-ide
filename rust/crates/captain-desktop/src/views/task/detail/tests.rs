use super::*;
use crate::store::model::{Dep, Verdict};
use crate::views::task::fixtures::{get, tree, with_run};

#[test]
fn meta_lists_verdict_phase_run_and_where_it_works() {
    let mut d = tree();
    d.nodes[0].repo = Some("/Users/x/repos/captain".into());
    d.nodes[0].badges.done = 1;
    d.nodes[0].badges.total = 3;
    d.nodes[0].model = Some("opus".into());
    d.nodes[0].effort = Some("high".into());
    assert_eq!(meta(&d, get(&d, "t_1")), "opus · high · 1/3 · 仓库 captain");
    d.nodes[3].verdict = Some(Verdict {
        stage: "commands".into(),
        result: "fail".into(),
        passed: Some(1),
        total: Some(3),
    });
    with_run(&mut d, "t_3", "r_1", "sonnet");
    assert_eq!(meta(&d, get(&d, "t_3")), "FAIL 1/3 检查");
    assert_eq!(
        detail(&d, get(&d, "t_3")).run.as_deref(),
        Some("执行者 · sonnet")
    );
}

#[test]
fn a_running_check_hides_the_old_verdict() {
    let mut d = tree();
    d.nodes[3].verdict = Some(Verdict {
        stage: "acceptance".into(),
        result: "pass".into(),
        passed: Some(2),
        total: Some(2),
    });
    let ev = detail(&d, get(&d, "t_3")).evidence;
    assert_eq!(ev, Some((Evidence::Pass, "PASS 2/2".into())));
    with_run(&mut d, "t_9", "r_v", "haiku");
    if let Some(r) = d.runs.get_mut("r_v") {
        r.role = "verifier".into();
        r.task_id = Some("t_3".into());
    }
    let x = detail(&d, get(&d, "t_3"));
    assert_eq!(x.evidence, Some((Evidence::Checking, "验收中…".into())));
    // The status says 验收中; the meta line adds no second word for it.
    assert!(!meta(&d, get(&d, "t_3")).contains('中'));
}

#[test]
fn a_void_ask_turns_pass_into_bad() {
    let mut d = tree();
    d.nodes[3].verdict = Some(Verdict {
        result: "pass".into(),
        ..Verdict::default()
    });
    d.loose_asks.push(Ask {
        task_id: Some("t_3".into()),
        state: "open".into(),
        body: "the worktree changed during the check, so the verdict is void.".into(),
        ..Ask::default()
    });
    let ev = detail(&d, get(&d, "t_3")).evidence;
    assert_eq!(ev.map(|e| e.0), Some(Evidence::Bad));
}

#[test]
fn deps_wave_run_cost_and_text() {
    let mut d = tree();
    d.deps.push(Dep {
        blocker_id: "t_3".into(),
        blocked_id: "t_2".into(),
    });
    d.nodes[1].wave = Some(1);
    d.nodes[1].on_critical_path = true;
    d.nodes[1].brief = "  做这个\n".into();
    d.nodes[1].badges.cost_usd = 0.25;
    d.nodes[1].badges.own_cost_usd = 0.05;
    with_run(&mut d, "t_2", "r_1", "opus");
    if let Some(r) = d.runs.get_mut("r_1") {
        r.taken_over = true;
    }
    let x = detail(&d, get(&d, "t_2"));
    assert_eq!(x.waits, ["任务t_3"]);
    assert!(x.holds.is_empty());
    assert_eq!(detail(&d, get(&d, "t_3")).holds, ["任务t_2"]);
    assert_eq!(x.wave.as_deref(), Some("批次 2 · 关键"));
    assert_eq!(
        x.run.as_deref(),
        Some("执行者 · opus · 你已接管：按键直接发给它")
    );
    assert_eq!(
        x.cost.as_deref(),
        Some("花费 $0.25（本节点 $0.050，其余是子任务）")
    );
    assert_eq!(x.brief, "做这个");
    // The root has no wave line even when the scheduler gave it one.
    d.nodes[0].wave = Some(0);
    assert!(detail(&d, get(&d, "t_1")).wave.is_none());
}
