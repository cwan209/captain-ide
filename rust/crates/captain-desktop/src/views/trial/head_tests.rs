use serde_json::json;

use super::head::of;
use super::model::{TrialView, parse};
use crate::views::status::Status;

fn trial(state: &str, verdicts: [&str; 2]) -> TrialView {
    let [a, b] = verdicts;
    parse(
        &json!({"trial": "tr_1", "task": "t_1", "state": state, "variants": [
        {"variant": 1, "model": "opus", "effort": "high", "outcome": "finished", "costUsd": 0.6,
         "verify": {"verdict": a}},
        {"variant": 2, "model": "haiku", "outcome": "finished", "costUsd": 0.1,
         "verify": {"verdict": b}}]}),
    )
    .unwrap_or_default()
}

#[test]
fn the_outcome_comes_first() {
    let t = trial("done", ["pass", "pass"]);
    assert_eq!(of(&t, None, None).title, "☆ 建议选 #2 haiku");
    assert_eq!(
        of(&trial("done", ["pass", "partial"]), None, None).title,
        "☆ 建议选 #1 opus:high"
    );
    assert_eq!(
        of(&trial("done", ["fail", "partial"]), None, None).title,
        "没有一份全过"
    );
    assert_eq!(
        of(&trial("running", ["", ""]), None, None).title,
        "同一个任务，2 份同时在做"
    );
    // Stopped, but one had passed by then: it can still be picked.
    assert_eq!(
        of(&trial("stopped", ["pass", ""]), None, None).title,
        "☆ 建议选 #1 opus:high"
    );
    assert_eq!(
        of(&trial("stopped", ["", ""]), None, None).title,
        "评测停了"
    );
}

#[test]
fn a_task_with_its_own_work_is_never_told_to_pick() {
    let mut t = trial("done", ["pass", "pass"]);
    t.baseline = Some(super::model::Baseline::default());
    let h = of(&t, None, None);
    assert_eq!(h.title, "全过的里面，#2 haiku 最便宜");
    assert!(h.why.contains("不能选"));
    // Its own work passed as well and was cheaper than any version.
    t.baseline = Some(super::model::Baseline {
        verdict: Some(super::model::BaseVerdict {
            verdict: "pass".into(),
            ..Default::default()
        }),
        ..Default::default()
    });
    assert_eq!(
        of(&t, None, Some(0.0001)).title,
        "全过的里面，#0 原来的最便宜"
    );
    assert_eq!(of(&t, None, Some(99.0)).title, h.title);
}

/// P27: a pick is checked again when the done-when changed after the eval began.
#[test]
fn a_pick_says_where_the_task_stands() {
    let mut t = trial("picked", ["pass", "pass"]);
    t.picked_variant = Some(2);
    t.pick_reason = Some("便宜".into());
    let done = of(&t, Some(Status::Done), None);
    assert_eq!(done.title, "★ 已选 #2 haiku");
    assert_eq!(done.why, "任务现在用这一份改动。理由：便宜");
    assert!(
        of(&t, Some(Status::Verifying), None)
            .why
            .contains("状态：验收中")
    );
}

/// 「都不用，正常开工」: the page went on suggesting a pick that the daemon refuses.
#[test]
fn nothing_is_suggested_while_the_task_is_at_work() {
    let t = trial("done", ["pass", "pass"]);
    for now in [Status::Running, Status::Idle, Status::Verifying] {
        assert_eq!(of(&t, Some(now), None).title, "任务正在照平常那样做");
    }
    assert!(
        of(&t, Some(Status::NeedsYou), None)
            .title
            .contains("建议选")
    );
}
