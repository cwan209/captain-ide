#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Model trial rows (§21): create, variants ending, done, stop, pick, history, task delete.

use captain_core::domains::runs::{CreateRunParams, RunTrial};
use captain_core::domains::tasks::{DeleteParams, TaskCreateParams};
use captain_core::domains::trials::{
    CreateTrialParams, NewTrialVariant, PickParams, StopTrialParams, TrialListParams,
    TrialResultsParams, VariantEndParams, VariantRunParams,
};
use captain_core::{Core, Ctx, RunRole, TrialOutcome, TrialState, VerdictResult};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-19T08:00:00.000Z")
}

fn task(core: &mut Core, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: "t".into(),
        parent_id: parent.map(str::to_owned),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn variant(model: &str, k: i64) -> NewTrialVariant {
    NewTrialVariant {
        model: model.into(),
        effort: Some("high".into()),
        branch: format!("captain/t-try-{k}"),
        worktree_path: format!("/wt/t-try-{k}"),
    }
}

fn create(core: &mut Core, task_id: &str, n: i64) -> String {
    let p = CreateTrialParams {
        task_id: task_id.into(),
        brief_snapshot: "do it".into(),
        brief_hash: "h".into(),
        base_sha: "abc".into(),
        budget_usd: 4.0,
        verifier_model: "sonnet".into(),
        variants: (1..=n)
            .map(|k| variant(if k == 1 { "opus" } else { "sonnet" }, k))
            .collect(),
        id: None,
    };
    let out = core.trial_create(&ctx(), &p).unwrap();
    assert_eq!(out.events[0].kind, "trial.started");
    assert_eq!(out.events[0].entity, "task");
    out.result.trial.trial.id
}

fn run(core: &mut Core, task_id: &str, trial_id: &str, k: i64) -> String {
    let p = CreateRunParams {
        task_id: Some(task_id.into()),
        role: RunRole::Worker,
        purpose: None,
        adapter: "claude-code".into(),
        model: "opus".into(),
        effort: None,
        cwd: "/wt".into(),
        session_ref: None,
        resumed_from: None,
        run_token: format!("0123456789abcdef-{trial_id}-{k}"),
        log_path: "/l".into(),
        id: None,
        trial: Some(RunTrial {
            trial_id: trial_id.into(),
            variant: k,
        }),
    };
    let id = core.run_create(&ctx(), &p).unwrap().result.run.run.id;
    core.trial_variant_set_run(
        &ctx(),
        &VariantRunParams {
            trial_id: trial_id.into(),
            variant: k,
            run_id: id.clone(),
        },
    )
    .unwrap();
    id
}

fn end(
    core: &mut Core,
    trial_id: &str,
    k: i64,
    cost: f64,
) -> captain_core::domains::trials::TrialFull {
    core.trial_variant_end(
        &ctx(),
        &VariantEndParams {
            trial_id: trial_id.into(),
            variant: k,
            outcome: Some(TrialOutcome::Finished),
            verdict: Some(VerdictResult::Pass),
            passed: Some(3),
            total: Some(3),
            cost_usd: Some(cost),
            ..VariantEndParams::default()
        },
    )
    .unwrap()
    .result
    .trial
}

#[test]
fn variants_end_then_trial_is_done_and_recorded() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 2);
    let r1 = run(&mut core, &t, &tr, 1);
    run(&mut core, &t, &tr, 2);

    // A variant run is not the task's current run.
    assert_eq!(core.task_get(&t).unwrap().task.current_run_id, None);
    assert_eq!(
        core.trial_of_run(&r1).unwrap(),
        Some(RunTrial {
            trial_id: tr.clone(),
            variant: 1
        })
    );
    assert!(core.trial_active_for_task(&t).unwrap());

    let one = end(&mut core, &tr, 1, 1.5);
    assert_eq!(one.trial.state, TrialState::Running);
    let two = end(&mut core, &tr, 2, 0.5);
    assert_eq!(two.trial.state, TrialState::Done);
    assert!((two.spent_usd() - 2.0).abs() < 1e-9);
    assert_eq!(
        core.trial_results(&TrialResultsParams::default())
            .unwrap()
            .len(),
        2
    );
    let (avg, n) = core.trial_avg_cost(None).unwrap();
    assert_eq!((avg, n), (Some(1.0), 2));
    // Split by model: a cheap model is not priced like an expensive one.
    let by = |m, e| core.trial_avg_cost_for(m, e, None).unwrap();
    assert_eq!(by(Some("opus"), None), (Some(1.5), 1));
    assert_eq!(by(Some("sonnet"), Some("high")), (Some(0.5), 1));
    assert_eq!(by(Some("sonnet"), Some("low")), (None, 0));
    assert_eq!(by(Some("haiku"), None), (None, 0));
    assert_eq!(core.trial_first_turn_cost("opus").unwrap(), None);
    assert!((core.trial_spent_since("2026-12-19T00:00:00.000Z").unwrap() - 2.0).abs() < 1e-9);

    let picked = core
        .trial_pick(
            &ctx(),
            &PickParams {
                trial_id: tr.clone(),
                variant: 2,
                reason: "cheapest".into(),
            },
        )
        .unwrap();
    assert_eq!(picked.result.trial.trial.state, TrialState::Picked);
    assert_eq!(picked.result.trial.trial.picked_variant, Some(2));
    assert!(picked.events.iter().any(|e| e.kind == "task.logged"));
    assert!(!core.trial_active_for_task(&t).unwrap());
    // Changing the pick is allowed.
    let again = core
        .trial_pick(
            &ctx(),
            &PickParams {
                trial_id: tr.clone(),
                variant: 1,
                reason: "better".into(),
            },
        )
        .unwrap();
    assert_eq!(again.result.trial.trial.picked_variant, Some(1));
}

#[test]
fn stop_closes_open_variants_with_their_spend() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 2);
    run(&mut core, &t, &tr, 1);
    end(&mut core, &tr, 1, 1.0);
    let out = core
        .trial_stop(
            &ctx(),
            &StopTrialParams {
                trial_id: tr.clone(),
                usage: vec![VariantEndParams {
                    trial_id: tr.clone(),
                    variant: 2,
                    cost_usd: Some(0.25),
                    ..VariantEndParams::default()
                }],
            },
        )
        .unwrap()
        .result
        .trial;
    assert_eq!(out.trial.state, TrialState::Stopped);
    assert_eq!(out.variants[0].outcome, TrialOutcome::Finished);
    assert_eq!(out.variants[1].outcome, TrialOutcome::Stopped);
    assert!((out.spent_usd() - 1.25).abs() < 1e-9);
    // Never ran: cannot be picked.
    assert!(
        core.trial_pick(
            &ctx(),
            &PickParams {
                trial_id: tr,
                variant: 2,
                reason: "x".into()
            }
        )
        .is_err()
    );
}

#[test]
fn refuses_parents_and_too_many_variants() {
    let mut core = Core::open_in_memory().unwrap();
    let parent = task(&mut core, None);
    task(&mut core, Some(&parent));
    let p = |task_id: &str, n: i64| CreateTrialParams {
        task_id: task_id.into(),
        brief_snapshot: "b".into(),
        brief_hash: "h".into(),
        base_sha: "abc".into(),
        budget_usd: 1.0,
        verifier_model: "sonnet".into(),
        variants: (1..=n).map(|k| variant("sonnet", k)).collect(),
        id: None,
    };
    let e = core.trial_create(&ctx(), &p(&parent, 2)).unwrap_err();
    assert_eq!(e.body.code.as_str(), "validation");
    let leaf = task(&mut core, None);
    let e = core.trial_create(&ctx(), &p(&leaf, 5)).unwrap_err();
    assert_eq!(e.body.code.as_str(), "validation");
}

#[test]
fn deleting_the_task_keeps_results_only() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 1);
    end(&mut core, &tr, 1, 0.5);
    core.task_delete(
        &ctx(),
        &DeleteParams {
            id: t.clone(),
            delete_branches: None,
            extra: serde_json::Map::new(),
        },
    )
    .unwrap();
    assert!(
        core.trial_list(&TrialListParams::default())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        core.trial_results(&TrialResultsParams::default())
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn replaying_the_log_rebuilds_trials() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 2);
    run(&mut core, &t, &tr, 1);
    run(&mut core, &t, &tr, 2);
    end(&mut core, &tr, 1, 1.0);
    end(&mut core, &tr, 2, 0.5);
    core.trial_pick(
        &ctx(),
        &PickParams {
            trial_id: tr,
            variant: 1,
            reason: "r".into(),
        },
    )
    .unwrap();
    let events = core
        .read_events(&captain_core::ReadEventsParams {
            limit: Some(1000),
            ..Default::default()
        })
        .unwrap();
    let mut fresh = Core::open_in_memory().unwrap();
    fresh.replay(&events).unwrap();
    let a = core.dump_tables().unwrap();
    let b = fresh.dump_tables().unwrap();
    for table in ["trials", "trial_variants", "trial_results"] {
        assert_eq!(a[table], b[table], "{table}");
    }
    let ids = |d: &std::collections::BTreeMap<
        String,
        Vec<serde_json::Map<String, serde_json::Value>>,
    >| {
        d["runs"]
            .iter()
            .map(|r| (r["trial_id"].clone(), r["variant"].clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&a), ids(&b));
}

#[test]
fn an_overrun_counts_in_estimates_and_sets_the_first_turn_floor() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 2);
    run(&mut core, &t, &tr, 1);
    run(&mut core, &t, &tr, 2);
    // 12/19: opus spent $0.222 on one turn against a $0.10 cap.
    core.trial_variant_end(
        &ctx(),
        &VariantEndParams {
            trial_id: tr.clone(),
            variant: 1,
            outcome: Some(TrialOutcome::OverBudget),
            cost_usd: Some(0.222),
            turns: Some(1),
            ..VariantEndParams::default()
        },
    )
    .unwrap();
    end(&mut core, &tr, 2, 0.04);
    assert_eq!(
        core.trial_avg_cost_for(Some("opus"), None, None).unwrap(),
        (Some(0.222), 1)
    );
    assert_eq!(core.trial_first_turn_cost("opus").unwrap(), Some(0.222));
    assert_eq!(core.trial_first_turn_cost("sonnet").unwrap(), None);
}

/// Exploratory P28 (12/22): deleting the task gave its trial's money back to the daily cap.
#[test]
fn a_deleted_tasks_trials_still_count_against_the_day() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let tr = create(&mut core, &t, 2);
    end(&mut core, &tr, 1, 1.5);
    end(&mut core, &tr, 2, 0.5);
    let made = core.trial_get(&tr).unwrap().trial.created_at;
    let spent = |c: &Core, since: &str| c.trial_spent_since(since).unwrap();
    assert!((spent(&core, &made) - 2.0).abs() < 1e-9);
    core.task_delete(
        &ctx(),
        &serde_json::from_value(serde_json::json!({ "id": t })).unwrap(),
    )
    .unwrap();
    assert!((spent(&core, &made) - 2.0).abs() < 1e-9);
    assert!(spent(&core, "2999-01-01T00:00:00.000Z").abs() < 1e-9);
}

#[test]
fn an_earlier_trial_lets_go_of_the_task_once_a_later_one_is_picked() {
    let mut core = Core::open_in_memory().unwrap();
    let t = task(&mut core, None);
    let mut trials = Vec::new();
    for _ in 0..2 {
        // Ids are ordered by their millisecond.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let tr = create(&mut core, &t, 1);
        run(&mut core, &t, &tr, 1);
        end(&mut core, &tr, 1, 0.1);
        trials.push(tr);
    }
    let pick = |core: &mut Core, tr: &str| {
        let p = PickParams {
            trial_id: tr.into(),
            variant: 1,
            reason: "x".into(),
        };
        core.trial_pick(&ctx(), &p).unwrap();
        core.trial_active_for_task(&t).unwrap()
    };
    assert!(pick(&mut core, &trials[0]), "the later one still waits");
    assert!(!pick(&mut core, &trials[1]));
}
