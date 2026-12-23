use serde_json::json;

use super::model::{TrialView, parse};
use super::race::{Stage, clock, criteria, lanes, own_cost, runs};

const NOW: i64 = 1_798_000_000;

fn at(ago: i64) -> String {
    // 2026-12-23T04:26:40Z is NOW.
    let s = 4 * 3600 + 26 * 60 + 40 - ago;
    format!(
        "2026-12-23T{:02}:{:02}:{:02}.000Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

fn trial(state: &str) -> TrialView {
    parse(
        &json!({"trial": "tr_1", "task": "t_1", "state": state, "variants": [
        {"variant": 1, "run": "r_1", "outcome": "running", "costUsd": 0.4},
        {"variant": 2, "run": "r_2", "outcome": "running", "durationSec": 150, "costUsd": 0.1},
        {"variant": 3, "run": "r_3", "outcome": "finished", "durationSec": 60,
         "verify": {"commands": "pass", "verdict": "pass"}},
        {"variant": 4, "run": "r_4", "outcome": "running"}]}),
    )
    .unwrap_or_default()
}

fn started() -> Vec<super::race::RunTimes> {
    runs(
        &json!({"items": [{"id": "r_1", "startedAt": at(200)}, {"id": "r_4", "startedAt": null},
        {"id": "r_2", "startedAt": at(200)}]}),
    )
}

#[test]
fn each_version_is_at_its_own_stage() {
    let got = lanes(&trial("running"), &started(), &[], &[], None, NOW);
    let stages: Vec<_> = got.iter().map(|l| l.stage).collect();
    assert_eq!(
        stages,
        [
            Stage::Working,
            Stage::Checking,
            Stage::Passed,
            Stage::Waiting
        ]
    );
    // The clock runs for the one at work, and stands still once a worker is done.
    let seconds: Vec<_> = got.iter().map(|l| l.seconds).collect();
    assert_eq!(seconds, [Some(200.0), Some(150.0), Some(60.0), None]);
}

/// Each step of a bar redraws the window, so a second must not be one.
#[test]
fn bars_move_in_steps() {
    let time = |now| lanes(&trial("running"), &started(), &[], &[], None, now)[0].time;
    // On the five-minute scale: 200 of 300 seconds.
    assert!((time(NOW) - 0.675).abs() < 1e-6, "{}", time(NOW));
    let moves = (NOW..NOW + 60)
        .filter(|s| (time(*s) - time(s + 1)).abs() > 1e-6)
        .count();
    assert!(moves <= 8, "{moves} moves in a minute");
}

#[test]
fn cost_bars_share_a_scale_with_the_tasks_own_work() {
    let t = trial("done");
    let alone = lanes(&t, &[], &[], &[], None, NOW);
    assert!((alone[0].cost - 1.0).abs() < 1e-6);
    let beside = lanes(&t, &[], &[], &[], Some(0.8), NOW);
    assert!((beside[0].cost - 0.5).abs() < 1e-6);
    // No clock runs in an eval that ended.
    assert_eq!(beside[0].seconds, None);
}

#[test]
fn broken_and_asking_versions() {
    let mut t = trial("running");
    t.variants[0].outcome = "asked".into();
    t.variants[1].outcome = "over_budget".into();
    t.variants[3].outcome = "stopped".into();
    let stage = |t: &TrialView, i: usize| lanes(t, &started(), &[], &[], None, NOW)[i].stage;
    assert_eq!(stage(&t, 0), Stage::Asking);
    assert!(stage(&t, 0).live());
    assert_eq!(stage(&t, 1), Stage::Short);
    assert_eq!(stage(&t, 3), Stage::Stopped);
    t.state = "stopped".into();
    assert!(!stage(&t, 0).live());
}

/// Workers often wait for their answer inside the turn, and the daemon still says `running`.
#[test]
fn a_question_open_to_the_person_shows_at_once() {
    let asking = ["r_1".to_owned()];
    let mut t = trial("running");
    assert_eq!(
        lanes(&t, &started(), &asking, &[], None, NOW)[0].stage,
        Stage::Asking
    );
    t.state = "stopped".into();
    assert_ne!(
        lanes(&t, &started(), &asking, &[], None, NOW)[0].stage,
        Stage::Asking
    );
}

#[test]
fn the_tasks_own_work_costs_what_it_took_without_the_evals() {
    let all = runs(&json!({"items": [
        {"id": "r_1", "role": "worker", "trialId": "tr_1", "costUsd": 0.005},
        {"id": "r_2", "role": "worker", "trialId": "tr_1", "costUsd": 0.3},
        {"id": "r_3", "role": "verifier", "trialId": "tr_1", "costUsd": 0.1},
        {"id": "r_4", "role": "worker", "trialId": null, "costUsd": 0.02},
        {"id": "r_5", "role": "verifier", "trialId": null, "costUsd": 0.1}]}));
    let near = |got: Option<f64>, want: f64| got.is_some_and(|g| (g - want).abs() < 1e-9);
    assert!(near(own_cost(&all, Some("r_1")), 0.025));
    assert!(near(own_cost(&all, None), 0.02));
    assert_eq!(own_cost(&all[1..3], None), None);
}

#[test]
fn a_version_that_changed_nothing_cannot_be_picked() {
    let t: TrialView = parse(&json!({"trial": "tr_1", "state": "stopped", "variants": [
        {"variant": 1, "diff": {"files": 0}}, {"variant": 2, "diff": {"files": 1}}]}))
    .unwrap_or_default();
    let can: Vec<_> = t.variants.iter().map(|v| t.can_pick(v)).collect();
    assert_eq!(can, [false, true]);
}

/// The version answered last is not the slower one.
#[test]
fn waiting_for_the_person_is_not_the_versions_time() {
    let ask = |run: &str, from, to: Option<i64>| {
        let state = if to.is_some() { "answered" } else { "open" };
        json!({"runId": run, "state": state, "createdAt": at(from), "answeredAt": to.map(at)})
    };
    let all = super::waits::waits(&json!({"items": [
        ask("r_1", 150, Some(100)), ask("r_1", 120, Some(90)), ask("r_1", 30, None),
        ask("r_2", 100, Some(70)), ask("r_9", 100, Some(0))]}));
    let got = lanes(&trial("running"), &started(), &[], &all, None, NOW);
    // Two questions at once count once; an open one stops the clock.
    assert_eq!((got[0].seconds, got[0].waited), (Some(110.0), 90));
    assert_eq!((got[1].seconds, got[1].waited), (Some(120.0), 30));
    assert_eq!((got[2].seconds, got[2].waited), (Some(60.0), 0));
}

#[test]
fn words() {
    assert_eq!(clock(65.4), "1:05");
    assert_eq!(clock(3729.0), "1:02:09");
    assert_eq!(criteria("- a\n\n- b", None), ["a", "b"]);
    assert_eq!(criteria("- a\n- b", Some(2)), ["a", "b"]);
    // The text changed since: the check was about other lines.
    assert!(criteria("- a\n- b", Some(3)).is_empty());
}
