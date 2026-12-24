use serde_json::json;

use super::labels::{
    Look, best, cost_label, diff_label, duration, model_effort, outcome_label,
    variant_verdict_label, verdict_label,
};
use super::model::{Presets, Stats, TrialView, list_items, parse};

fn trial() -> TrialView {
    parse(&json!({
        "trial": "tr_1", "task": "t_1", "state": "done", "budgetUsd": 2.0, "spentUsd": 0.9,
        "verifier": "claude", "pickedVariant": null, "newField": true,
        "variants": [
            {"variant": 1, "model": "opus", "effort": "high", "outcome": "finished", "costUsd": 0.6,
             "verify": {"verdict": "pass", "passed": 12, "total": 12}, "durationSec": 840,
             "diff": {"files": 3, "insertions": 40, "deletions": 2}},
            {"variant": 2, "model": "sonnet", "effort": null, "outcome": "finished", "costUsd": 0.2,
             "verify": {"verdict": "pass", "passed": 12, "total": 12}},
            {"variant": 3, "model": "haiku", "outcome": "over_budget", "costUsd": 0.1,
             "capUsd": 0.08, "overCap": true, "verify": {"verdict": "partial", "passed": 10, "total": 12}},
            {"variant": 4, "model": "haiku", "effort": "low", "outcome": "running", "durationSec": 30}
        ]
    }))
    .unwrap_or_default()
}

#[test]
fn reads_show_and_suggests_the_cheapest_pass() {
    let t = trial();
    assert_eq!(t.variants.len(), 4);
    assert_eq!(best(&t), Some(2));
    assert_eq!(model_effort(&t.variants[0]), "opus:high");
    assert_eq!(model_effort(&t.variants[1]), "sonnet");
    assert_eq!(diff_label(t.variants[0].diff.as_ref()), "3 个文件 +40 −2");
    assert_eq!(duration(t.variants[0].duration_sec), "14m");
    assert_eq!(duration(Some(3900.0)), "1h05");
    assert_eq!(duration(Some(62.0)), "1m02s");
}

#[test]
fn a_variant_failed_for_changing_nothing_says_so() {
    let v: super::model::Variant = parse(&json!({
        "variant": 2, "model": "sonnet", "outcome": "finished",
        "verify": {"commands": "none", "verdict": "fail"},
        "diff": {"files": 0, "insertions": 0, "deletions": 0}
    }))
    .unwrap_or_default();
    assert_eq!(variant_verdict_label(&v), ("没改动".into(), Look::Caution));
    // A verifier's fail keeps its counts, even on an empty diff.
    let judged: super::model::Variant = parse(&json!({
        "variant": 3, "model": "sonnet", "outcome": "finished",
        "verify": {"verdict": "fail", "passed": 0, "total": 3},
        "diff": {"files": 0, "insertions": 0, "deletions": 0}
    }))
    .unwrap_or_default();
    assert_eq!(variant_verdict_label(&judged).0, "不过 0/3");
    // Nobody judged it: "Done" read like a result (exploratory HS117, 12/24).
    let unread: super::model::Variant = parse(&json!({
        "variant": 4, "model": "sonnet", "outcome": "finished",
        "verify": {"commands": "none", "verdict": null, "summary": "Nothing was checked: x"},
        "diff": {"files": 0, "insertions": 0, "deletions": 0}
    }))
    .unwrap_or_default();
    assert_eq!(
        variant_verdict_label(&unread),
        ("没有结论".into(), Look::Caution)
    );
}

#[test]
fn only_a_pass_looks_like_success() {
    let t = trial();
    assert_eq!(
        verdict_label(t.variants[0].verify.as_ref()),
        ("通过 12/12".into(), Look::Success)
    );
    assert_eq!(
        verdict_label(t.variants[2].verify.as_ref()),
        ("部分 10/12".into(), Look::Caution)
    );
    assert_eq!(verdict_label(None).1, Look::Dim);
    let failed_cmds = parse(&json!({"commands": "fail", "verdict": "pass"})).ok();
    assert_eq!(verdict_label(failed_cmds.as_ref()).0, "命令挂");
    assert_eq!(outcome_label(&t.variants[2]), ("超预算", Look::Caution));
    // Worker ended, verdict pending.
    assert_eq!(outcome_label(&t.variants[3]).0, "跑完/验收中…");
    assert_eq!(
        cost_label(&t.variants[2]),
        ("$0.10 / 上限 $0.080 ⚠".into(), Look::Caution)
    );
    assert_eq!(cost_label(&t.variants[0]), ("$0.60".into(), Look::Plain));
}

fn presets() -> Presets {
    parse(&json!({
        "defaultPreset": "quick",
        "presets": {
            "deep": {"variants": ["opus:high"], "verifier": "claude", "budgetUsd": 5.0},
            "quick": {"variants": ["haiku", "sonnet"], "verifier": "commands", "budgetUsd": 1.0}
        },
        "dailyBudgetUsd": 10.0, "agentMaxBudgetUsd": 3.0, "spentTodayUsd": 8.5, "remainingUsd": 1.5
    }))
    .unwrap_or_default()
}

#[test]
fn presets_default_first() {
    let p = presets();
    assert_eq!(p.ordered(), ["quick", "deep"]);
    let none = Presets {
        default_preset: Some("gone".into()),
        ..presets()
    };
    assert_eq!(none.default_name().as_deref(), Some("deep"));
}

#[test]
fn list_and_stats() {
    let items =
        list_items(&json!({"items": [{"id": "tr_1", "state": "picked", "createdAt": "x"}]}));
    assert_eq!(items[0].state, "picked");
    assert!(list_items(&json!({})).is_empty());
    let s: Stats = parse(&json!({"groups": [{"model": "opus", "effort": "high", "size": null,
        "samples": 3, "passRate": 0.67, "avgCostUsd": 0.5, "avgDurationSec": 600, "lowSample": true}]}))
    .unwrap_or_default();
    assert!(s.groups[0].low_sample);
}

#[test]
fn a_report_is_a_few_plain_lines() {
    use super::labels::report_lines;
    assert!(report_lines("  \n", 3).is_empty());
    assert_eq!(
        report_lines("\u{1b}[31mFAIL\u{1b}[0m test_empty\n\nmore\nand more", 2),
        ["FAIL test_empty", "more…"]
    );
    let long = "x".repeat(200);
    assert_eq!(report_lines(&long, 3)[0].chars().count(), 121);
}

#[test]
fn the_original_says_whose_check_it_is() {
    use super::labels::whose_check;
    use super::model::{BaseVerdict, Baseline};
    let b = Baseline {
        verdict: Some(BaseVerdict {
            verdict: "pass".into(),
            passed: Some(9),
            total: Some(9),
        }),
        ..Baseline::default()
    };
    assert_eq!(whose_check(&b, Some(9)), "任务自己上次的验收");
    assert_eq!(
        whose_check(&b, Some(8)),
        "任务自己上次的验收，按 9 项算；这次评测按 8 项"
    );
}
