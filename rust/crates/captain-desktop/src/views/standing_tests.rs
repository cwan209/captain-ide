use super::*;
use crate::store::model::Ask;
use crate::ui::language::set_for_this_thread;
use crate::views::sidebar::rollup::Rollup;
use crate::views::status::done_of;
use crate::views::task::fixtures::{dep, get, tree};

fn both(d: &Data, id: &str) -> (Option<String>, Option<String>) {
    let n = get(d, id);
    let status = Rollup::new(d).status(d, n);
    let zh = standing(d, n, status, done_of(d, n));
    set_for_this_thread(Some(true));
    let en = standing(d, n, status, done_of(d, n));
    set_for_this_thread(None);
    (zh, en)
}

fn says(d: &Data, id: &str, zh: &str, en: &str) {
    assert_eq!(both(d, id), (Some(zh.to_owned()), Some(en.to_owned())));
}

fn set(d: &mut Data, id: &str, state: &str) {
    for n in d.nodes.iter_mut().filter(|n| n.id == id) {
        n.display_state = state.into();
    }
}

fn ask(task: &str, kind: &str) -> Ask {
    Ask {
        id: "a".into(),
        task_id: Some(task.into()),
        kind: kind.into(),
        state: "open".into(),
        ..Ask::default()
    }
}

#[test]
fn a_task_says_how_far_it_is_and_nothing_once_done() {
    let mut d = tree();
    d.nodes[0].badges.total = 2;
    says(&d, "t_1", "还没开始", "Not started");
    set(&mut d, "t_1", "running");
    set(&mut d, "t_2", "done");
    says(&d, "t_1", "进行中 · 1/2", "Working · 1/2");
    set(&mut d, "t_1", "failed");
    says(&d, "t_1", "失败 · 1/2", "Failed · 1/2");
    set(&mut d, "t_1", "done");
    assert_eq!(both(&d, "t_1"), (None, None));
    set(&mut d, "t_1", "verify");
    says(&d, "t_1", "正在验收", "Checking the result");
}

#[test]
fn a_task_nobody_is_at_says_so_and_what_is_left() {
    let mut d = tree();
    d.nodes[0].badges.total = 2;
    let idle = |d: &Data, id| standing(d, get(d, id), Status::Idle, done_of(d, get(d, id)));
    assert_eq!(idle(&d, "t_1").as_deref(), Some("没人在做 · 还剩 2 个"));
    assert_eq!(idle(&d, "t_3").as_deref(), Some("没人在做"));
    set(&mut d, "t_2", "done");
    set(&mut d, "t_3", "done");
    assert_eq!(idle(&d, "t_1").as_deref(), Some("没人在做"));
    assert_eq!(tone(Status::Idle), Tone::Muted);
}

#[test]
fn what_waits_for_the_person_says_for_what() {
    let mut d = tree();
    d.loose_asks = vec![ask("t_3", "plan_review")];
    says(&d, "t_3", "等你处理 · 看计划", "Needs you · review plan");
    // The task above it only has something inside that asks.
    says(&d, "t_1", "等你处理", "Needs you");
    d.loose_asks = vec![ask("t_3", "permission")];
    says(&d, "t_3", "等你处理 · 要你批准", "Needs you · permission");
}

#[test]
fn a_task_names_what_it_waits_for() {
    let mut d = tree();
    set(&mut d, "t_3", "blocked");
    // Its parent is paused: there is no task to name.
    says(&d, "t_3", "等待中", "Waiting");
    d.deps.push(dep("t_2", "t_3"));
    says(&d, "t_3", "等「任务t_2」", "Waits for “任务t_2”");
    d.deps.push(dep("t_4", "t_3"));
    says(
        &d,
        "t_3",
        "等「任务t_2」和另外 1 个",
        "Waits for “任务t_2” and 1 more",
    );
    for n in d.nodes.iter_mut().filter(|n| n.id == "t_2") {
        n.intent = "done".into();
    }
    says(&d, "t_3", "等「任务t_4」", "Waits for “任务t_4”");
}

#[test]
fn a_plan_changed_after_it_was_handed_in_says_so() {
    let mut d = tree();
    let status = Status::Planning;
    let words = |d: &Data| standing(d, get(d, "t_3"), status, None);
    assert_eq!(words(&d).as_deref(), Some("正在写计划"));
    d.loose_asks = vec![ask("t_3", "plan_review")];
    assert_eq!(words(&d).as_deref(), Some("正在改计划"));
}
