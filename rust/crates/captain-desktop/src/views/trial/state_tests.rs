use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::launch::Spec;
use super::req::Req;
use super::state::{Notice, TrialState};

#[allow(clippy::unnecessary_wraps)]
pub(super) fn ok(v: Value) -> Result<Value, CaptainError> {
    Ok(v)
}

fn presets() -> Value {
    json!({"defaultPreset": "quick", "dailyBudgetUsd": 10.0, "agentMaxBudgetUsd": 3.0,
           "spentTodayUsd": 0.0, "remainingUsd": 10.0,
           "presets": {"quick": {"variants": ["haiku", "sonnet"], "verifier": "commands", "budgetUsd": 1.0}}})
}

pub(super) fn show(state: &str) -> Value {
    json!({"trial": "tr_2", "task": "t_1", "state": state, "budgetUsd": 1.0, "spentUsd": 0.3,
           "verifier": "commands", "variants": [
             {"variant": 1, "model": "haiku", "outcome": "finished", "costUsd": 0.1,
              "verify": {"verdict": "pass"}},
             {"variant": 2, "model": "sonnet", "outcome": "finished", "costUsd": 0.2,
              "verify": {"verdict": "pass"}}]})
}

/// A leaf with two trials, the newest shown.
pub(super) fn opened() -> TrialState {
    let mut s = TrialState::default();
    let reqs = s.open("t_1", true);
    assert_eq!(reqs, [Req::Presets, Req::List { task: "t_1".into() }]);
    s.reply(&Req::Presets, ok(presets()));
    let list =
        json!({"items": [{"id": "tr_2", "state": "done"}, {"id": "tr_1", "state": "picked"}]});
    let next = s.reply(&Req::List { task: "t_1".into() }, ok(list));
    assert_eq!(
        next,
        [Req::Show {
            trial: "tr_2".into()
        }]
    );
    s.reply(&next[0], ok(show("done")));
    s
}

#[test]
fn shows_the_newest_and_steps_between_trials() {
    let mut s = opened();
    assert_eq!(s.shown.as_ref().map(|t| t.trial.as_str()), Some("tr_2"));
    assert_eq!(
        s.step(false),
        [Req::Show {
            trial: "tr_1".into()
        }]
    );
    assert_eq!(s.current().map(|t| t.id.as_str()), Some("tr_1"));
    // A late answer for the trial moved away from is dropped.
    s.reply(
        &Req::Show {
            trial: "tr_2".into(),
        },
        ok(show("done")),
    );
    assert_eq!(s.shown.as_ref().map(|t| t.trial.as_str()), Some("tr_2"));
    s.shown = None;
    s.reply(
        &Req::Show {
            trial: "tr_2".into(),
        },
        ok(show("done")),
    );
    assert_eq!(s.shown, None);
}

#[test]
fn a_change_during_a_read_reads_again_after_it() {
    let mut s = opened();
    assert_eq!(s.changed(), [Req::List { task: "t_1".into() }]);
    assert!(s.changed().is_empty());
    let again = s.reply(&Req::List { task: "t_1".into() }, ok(json!({"items": []})));
    assert_eq!(again, [Req::List { task: "t_1".into() }]);
}

#[test]
fn eval_waits_for_presets_then_estimates_then_starts() {
    let mut s = TrialState::default();
    s.open("t_1", true);
    s.reply(&Req::List { task: "t_1".into() }, ok(json!({"items": []})));
    assert_eq!(s.eval(None), [Req::Presets]);
    let est = s.reply(&Req::Presets, ok(presets()));
    let spec = Spec::Preset("quick".into());
    assert_eq!(
        est,
        [Req::Estimate {
            task: "t_1".into(),
            spec: spec.clone()
        }]
    );
    assert!(est[0].dry_run() && !est[0].confirmed());
    // No go before the estimate is in.
    assert!(s.confirm_launch().is_empty());
    s.reply(
        &est[0],
        ok(json!({"estimate": {"totalUsd": 0.4, "perVariantUsd": [0.1, 0.3]}})),
    );
    let start = s.confirm_launch();
    assert_eq!(
        start,
        [Req::Start {
            task: "t_1".into(),
            spec
        }]
    );
    assert!(start[0].confirmed());
    let after = s.reply(&start[0], ok(json!({"trial": {"id": "tr_3"}})));
    assert_eq!(after, [Req::Presets, Req::List { task: "t_1".into() }]);
    assert!(matches!(s.notice, Some(Notice::Info(_))));
}

/// The button names the budget, so one press is the go; the estimate can still stop it.
#[test]
fn one_press_starts_unless_the_estimate_refuses() {
    let mut s = opened();
    let est = s.go(None);
    let start = s.reply(&est[0], ok(json!({"estimate": {"totalUsd": 0.4}})));
    assert!(matches!(start.as_slice(), [Req::Start { .. }]));
    assert_eq!(s.launch, None);
    // Once more: the models, verifier and budget of the trial on screen.
    let again = Spec::again(
        s.shown
            .as_ref()
            .unwrap_or(&super::model::TrialView::default()),
    );
    let est = s.go(Some(again));
    assert_eq!(
        est[0].params(),
        json!({"taskId": "t_1", "variants": ["haiku", "sonnet"], "verifier": "commands", "budgetUsd": 1.0})
    );
    assert!(
        s.reply(&est[0], ok(json!({"estimate": {"totalUsd": 1.5}})))
            .is_empty()
    );
    let left = s.launch.as_ref().map(|l| (l.go, l.refused.is_some()));
    assert_eq!(left, Some((false, true)));
}

#[test]
fn a_task_with_subtasks_reads_every_tasks_trials() {
    let mut s = TrialState::default();
    assert_eq!(s.open("t_root", false), [Req::Presets, Req::All]);
    let items = json!({"items": [{"id": "tr_1", "taskId": "t_a", "state": "picked"},
        {"id": "tr_3", "taskId": "t_a", "state": "running"},
        {"id": "tr_2", "taskId": "t_b", "state": "done"}]});
    s.reply(&Req::All, ok(items));
    assert_eq!(s.newest_of("t_a"), Some("running"));
    assert_eq!(s.newest_of("t_c"), None);
}

#[test]
fn none_of_them_starts_the_task_itself() {
    let mut s = opened();
    let reqs = s.start_task();
    assert_eq!(reqs[0].method(), "run.start");
    assert_eq!(reqs[0].params(), json!({"taskId": "t_1"}));
    s.reply(&reqs[0], ok(json!({})));
    assert!(matches!(s.notice, Some(Notice::Info(_))));
}

#[test]
fn an_estimate_over_budget_cannot_start() {
    let mut s = opened();
    let est = s.eval(None);
    s.reply(&est[0], ok(json!({"estimate": {"totalUsd": 1.5}})));
    let refused = s.launch.as_ref().and_then(|l| l.refused.clone());
    assert_eq!(refused.as_deref(), Some("预估 ~$1.50 超过预算 $1.00，不跑"));
    assert!(s.confirm_launch().is_empty());
    let mut e = CaptainError::new(ErrorCode::Conflict, "over");
    e.body.data = Some(json!({"reason": "daily_budget"}));
    s.reply(&est[0], Err(e));
    let refused = s.launch.as_ref().and_then(|l| l.refused.clone());
    assert_eq!(refused.as_deref(), Some("24 小时内的评测额度用完了，不跑"));
}

#[test]
fn parents_and_bad_typed_variants_are_refused() {
    let mut s = TrialState::default();
    assert_eq!(s.open("t_p", false), [Req::Presets, Req::All]);
    assert!(s.eval(Some("quick".into())).is_empty());
    assert!(matches!(s.notice, Some(Notice::Error(_))));
    let mut leaf = opened();
    assert!(leaf.eval_custom("a b c d e", None, 1.0).is_err());
    assert!(leaf.eval_custom("opus", None, 0.0).is_err());
    let r = leaf.eval_custom("opus:high", Some("claude".into()), 2.0);
    assert!(matches!(r.as_deref(), Ok([Req::Estimate { .. }])));
}

fn show_req(trial: &str) -> Req {
    Req::Show {
        trial: trial.into(),
    }
}

#[test]
fn a_pick_gives_its_own_reason_and_needs_a_finished_trial() {
    let mut s = opened();
    assert_eq!(s.pick(9), None, "no such variant");
    let best = s.pick(1);
    let reason = |r: Option<Req>| match r {
        Some(Req::Pick { trial, reason, .. }) => (trial, reason),
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(best.clone()).1, "验收全过里最便宜的");
    // It shows as picked at once, so there is nothing more to pick until it is taken back.
    let picked = |s: &TrialState| s.on_screen().and_then(|t| t.picked_variant);
    assert_eq!(picked(&s), Some(1));
    assert_eq!(s.pick(2), None);
    s.let_go(&best.expect("picked"));
    assert_eq!(picked(&s), None);
    let (trial, why) = reason(s.pick(2));
    assert_eq!(trial, "tr_2");
    assert_eq!(why, "在评测页选的：验收 通过，花费 $0.20");
    let mut s = opened();
    s.reply(&show_req("tr_2"), ok(show("running")));
    assert_eq!(s.pick(1), None);
}

/// P22: variant numbers repeat in every trial.
#[test]
fn a_held_pick_stays_on_its_own_trial() {
    let mut s = opened();
    let held = s.pick(1).expect("picked");
    let next = s.step(false);
    // tr_1 is not read yet: the cards on screen are still tr_2's.
    assert_eq!(s.pick(2), None);
    let mut other = show("done");
    other["trial"] = json!("tr_1");
    s.reply(&next[0], ok(other));
    assert_eq!(s.on_screen().and_then(|t| t.picked_variant), None);
    // Its answer says nothing about the trial on screen, nor about another task.
    assert!(s.reply(&held, ok(json!({}))).is_empty());
    assert_eq!(s.shown.as_ref().and_then(|t| t.picked_variant), None);
    assert!(matches!(s.pick(1), Some(Req::Pick { trial, .. }) if trial == "tr_1"));
}

#[test]
fn leaving_the_task_does_not_forget_a_held_pick() {
    let mut s = opened();
    let held = s.pick(1).expect("picked");
    s.open("t_2", true);
    s.open("t_1", true);
    s.shown = opened().shown;
    assert!(s.holds(&held));
    assert_eq!(s.pick(2), None);
}

#[test]
fn a_refused_pick_brings_the_buttons_back() {
    let mut s = opened();
    let pick = s.pick(1).expect("picked");
    s.busy = pick.busy();
    let refused = Err(CaptainError::new(ErrorCode::Conflict, "live run"));
    assert!(s.reply(&pick, refused).is_empty());
    assert_eq!((s.busy, s.pick(2).is_some()), (None, true));
}

#[test]
fn a_pick_in_an_older_trial_stays_on_it() {
    let mut s = opened();
    let next = s.step(false);
    let mut older = show("done");
    older["trial"] = json!("tr_1");
    s.reply(&next[0], ok(older));
    let pick = Req::Pick {
        trial: "tr_1".into(),
        variant: 1,
        reason: "cheapest".into(),
    };
    s.reply(&pick, ok(json!({"branch": "captain/t_1"})));
    assert_eq!(s.current().map(|t| t.id.as_str()), Some("tr_1"));
}

#[test]
fn stop_takes_one_press_while_the_eval_runs() {
    let mut s = opened();
    assert_eq!(s.stop(), None, "nothing running");
    s.reply(&show_req("tr_2"), ok(show("running")));
    let stop = s.stop().expect("running");
    assert_eq!(stop.params(), json!({"trialId": "tr_2"}));
    assert!(s.stopping());
    s.let_go(&stop);
    assert!(!s.stopping());
}

#[test]
fn a_write_says_what_it_waits_on_and_a_pick_shows_at_once() {
    let mut s = opened();
    let pick = Req::Pick {
        trial: "tr_2".into(),
        variant: 1,
        reason: "cheapest".into(),
    };
    assert!(pick.busy().is_some());
    s.busy = pick.busy();
    let next = s.reply(&pick, ok(json!({"branch": "captain/t_1"})));
    assert_eq!(s.busy, None);
    assert_eq!(s.shown.as_ref().and_then(|t| t.picked_variant), Some(1));
    assert!(next.contains(&Req::Presets));
}

#[test]
fn spend_moving_reads_the_daily_total_again() {
    let mut s = opened();
    let again = [Req::Presets, Req::Asks { task: "t_1".into() }];
    let show_req = Req::Show {
        trial: "tr_2".into(),
    };
    // The same answer again: nothing to read.
    assert!(s.reply(&show_req, ok(show("done"))).is_empty());
    let mut more = show("done");
    more["spentUsd"] = json!(0.5);
    assert_eq!(s.reply(&show_req, ok(more.clone())), again);
    // A verdict landing moves no spend on the trial, but its verifier run cost something.
    more["variants"][0]["verify"] =
        json!({"commands": "pass", "verdict": "pass", "passed": 2, "total": 2});
    assert_eq!(s.reply(&show_req, ok(more)), again);
}

#[test]
fn the_started_note_goes_once_the_eval_ends() {
    let mut s = opened();
    let show_req = Req::Show {
        trial: "tr_2".into(),
    };
    s.reply(&show_req, ok(show("running")));
    s.notice = Some(Notice::Info("评测开始了".into()));
    s.reply(&show_req, ok(show("done")));
    assert_eq!(s.notice, None);
}
