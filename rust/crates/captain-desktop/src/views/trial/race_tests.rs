use serde_json::json;

use super::model::{TrialView, parse};
use super::race::{Stage, clock, criteria, lanes, runs};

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
    let got = lanes(&trial("running"), &started(), None, NOW);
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
    let time = |now| lanes(&trial("running"), &started(), None, now)[0].time;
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
    let alone = lanes(&t, &[], None, NOW);
    assert!((alone[0].cost - 1.0).abs() < 1e-6);
    let beside = lanes(&t, &[], Some(0.8), NOW);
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
    let stage = |t: &TrialView, i: usize| lanes(t, &started(), None, NOW)[i].stage;
    assert_eq!(stage(&t, 0), Stage::Asking);
    assert!(stage(&t, 0).live());
    assert_eq!(stage(&t, 1), Stage::Short);
    assert_eq!(stage(&t, 3), Stage::Stopped);
    t.state = "stopped".into();
    assert!(!stage(&t, 0).live());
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
