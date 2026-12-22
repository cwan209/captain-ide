use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::launch::Spec;
use super::req::Req;
use super::state::{Notice, TrialState};

#[allow(clippy::unnecessary_wraps)]
fn ok(v: Value) -> Result<Value, CaptainError> {
    Ok(v)
}

fn presets() -> Value {
    json!({"defaultPreset": "quick", "dailyBudgetUsd": 10.0, "agentMaxBudgetUsd": 3.0,
           "spentTodayUsd": 0.0, "remainingUsd": 10.0,
           "presets": {"quick": {"variants": ["haiku", "sonnet"], "verifier": "commands", "budgetUsd": 1.0}}})
}

fn show(state: &str) -> Value {
    json!({"trial": "tr_2", "task": "t_1", "state": state, "budgetUsd": 1.0, "spentUsd": 0.3,
           "verifier": "commands", "variants": [
             {"variant": 1, "model": "haiku", "outcome": "finished", "costUsd": 0.1,
              "verify": {"verdict": "pass"}},
             {"variant": 2, "model": "sonnet", "outcome": "finished", "costUsd": 0.2,
              "verify": {"verdict": "pass"}}]})
}

/// A leaf with two trials, the newest shown.
fn opened() -> TrialState {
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
    assert_eq!(s.open("t_p", false), [Req::Presets]);
    assert!(s.eval(Some("quick".into())).is_empty());
    assert!(matches!(s.notice, Some(Notice::Error(_))));
    let mut leaf = opened();
    assert!(leaf.eval_custom("a b c d e", None, 1.0).is_err());
    assert!(leaf.eval_custom("opus", None, 0.0).is_err());
    let r = leaf.eval_custom("opus:high", Some("claude".into()), 2.0);
    assert!(matches!(r.as_deref(), Ok([Req::Estimate { .. }])));
}

#[test]
fn diff_two_variants_file_by_file() {
    let mut s = opened();
    // One ticked diffs it against its base; a second tick diffs the two.
    assert_eq!(s.compare(1).len(), 1);
    assert_eq!(s.compared(), [1]);
    let list = s.compare(2);
    let want = Req::Diff {
        trial: "tr_2".into(),
        a: 1,
        b: Some(2),
        path: None,
    };
    assert_eq!(list, std::slice::from_ref(&want));
    assert_eq!(list[0].params(), json!({"trialId": "tr_2", "a": 1, "b": 2}));
    let files = json!({"files": [
        {"path": "a.rs", "status": "modified", "additions": 3, "deletions": 1},
        {"path": "logo.png", "status": "added", "binary": true}]});
    let parts = s.reply(&want, ok(files));
    let part = Req::Diff {
        trial: "tr_2".into(),
        a: 1,
        b: Some(2),
        path: Some("a.rs".into()),
    };
    assert_eq!(parts, std::slice::from_ref(&part));
    assert!(!s.diff.as_ref().is_some_and(super::diff::DiffView::ready));
    s.reply(&part, ok(json!({"patch": "@@ -1 +1 @@\n-x\n+y\n"})));
    let d = s.diff.clone().unwrap_or_default();
    assert!(d.ready());
    assert_eq!(d.title, "#1 ↔ #2");
    assert_eq!(d.files[0].patch.as_deref(), Some("@@ -1 +1 @@\n-x\n+y\n"));
    assert_eq!(d.files[1].patch, None);
    assert_eq!(s.compared(), [1, 2]);
    // Unticking one leaves the other against its base; unticking that closes the diff.
    s.compare(1);
    assert_eq!(s.compared(), [2]);
    assert!(s.compare(2).is_empty() && s.diff.is_none());
    // A third tick replaces the older of two.
    s.compare(1);
    s.compare(2);
    s.compare(3);
    assert_eq!(s.compared(), [2, 3]);
}

#[test]
fn pick_needs_a_reason_and_a_finished_trial() {
    let mut s = opened();
    assert_eq!(s.suggested_reason(1), "验收全过里最便宜的");
    assert_eq!(s.suggested_reason(2), "");
    assert!(s.pick("x").is_err(), "no variant chosen");
    assert!(s.start_pick(1));
    assert!(s.pick("  ").is_err());
    let r = s.pick(" 最便宜 ");
    assert_eq!(
        r,
        Ok(Req::Pick {
            trial: "tr_2".into(),
            variant: 1,
            reason: "最便宜".into()
        })
    );
    s.reply(
        &Req::Show {
            trial: "tr_2".into(),
        },
        ok(show("running")),
    );
    assert!(s.pick("x").is_err());
}

#[test]
fn the_pick_box_closes_when_the_tab_moves_to_another_trial() {
    let mut s = opened();
    assert!(s.start_pick(1));
    let next = s.step(false);
    assert_eq!(s.picking, None);
    // tr_1 is not read yet: the cards on screen are still tr_2's.
    assert!(!s.start_pick(1));
    let mut other = show("done");
    other["trial"] = json!("tr_1");
    s.reply(&next[0], ok(other));
    assert!(s.start_pick(1));
    assert!(matches!(s.pick("x"), Ok(Req::Pick { trial, .. }) if trial == "tr_1"));
}

#[test]
fn a_trial_started_elsewhere_closes_the_pick_box() {
    let mut s = opened();
    assert!(s.start_pick(1));
    // The same trial read again keeps it open.
    s.reply(
        &Req::Show {
            trial: "tr_2".into(),
        },
        ok(show("done")),
    );
    assert!(s.picking.is_some());
    let list =
        json!({"items": [{"id": "tr_3", "state": "running"}, {"id": "tr_2", "state": "done"}]});
    let next = s.reply(&Req::List { task: "t_1".into() }, ok(list));
    let mut new = show("running");
    new["trial"] = json!("tr_3");
    s.reply(&next[0], ok(new));
    assert_eq!(s.picking, None);
}

#[test]
fn a_failed_pick_opens_its_box_again_only_on_its_own_trial() {
    let refused = || Err(CaptainError::new(ErrorCode::Conflict, "live run"));
    let pick = Req::Pick {
        trial: "tr_2".into(),
        variant: 1,
        reason: "cheapest".into(),
    };
    let mut s = opened();
    s.reply(&pick, refused());
    assert_eq!(s.picking.as_ref().map(|p| p.variant), Some(1));
    let mut moved = opened();
    moved.step(false);
    moved.reply(&pick, refused());
    assert_eq!(moved.picking, None);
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
fn stop_takes_two_presses() {
    let mut s = opened();
    assert!(s.stop().is_empty(), "nothing running");
    s.reply(
        &Req::Show {
            trial: "tr_2".into(),
        },
        ok(show("running")),
    );
    assert!(s.stop().is_empty());
    assert!(s.stop_armed());
    s.disarm();
    assert!(s.stop().is_empty());
    assert_eq!(
        s.stop(),
        [Req::Stop {
            trial: "tr_2".into()
        }]
    );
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
    let show_req = Req::Show {
        trial: "tr_2".into(),
    };
    // The same answer again: nothing to read.
    assert!(s.reply(&show_req, ok(show("done"))).is_empty());
    let mut more = show("done");
    more["spentUsd"] = json!(0.5);
    assert_eq!(s.reply(&show_req, ok(more.clone())), [Req::Presets]);
    // A verdict landing moves no spend on the trial, but its verifier run cost something.
    more["variants"][0]["verify"] =
        json!({"commands": "pass", "verdict": "pass", "passed": 2, "total": 2});
    assert_eq!(s.reply(&show_req, ok(more)), [Req::Presets]);
}

#[test]
fn ticking_the_original_compares_a_variant_with_the_tasks_own_work() {
    let mut s = opened();
    // #0 alone: ticked, nothing to read yet.
    assert!(s.compare(0).is_empty());
    assert_eq!(s.compared(), [0]);
    let reqs = s.compare(2);
    assert_eq!(
        reqs,
        [Req::Diff {
            trial: "tr_2".into(),
            a: 2,
            b: Some(0),
            path: None,
        }]
    );
    assert_eq!(s.compared(), [2, 0]);
    assert_eq!(
        s.diff.as_ref().map(|d| d.title.as_str()),
        Some("#2 ↔ #0 原来的")
    );
    s.compare(2);
    assert_eq!(s.compared(), [0]);
    assert!(s.compare(0).is_empty() && s.diff.is_none());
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
