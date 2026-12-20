use captain_protocol::{CaptainError, ErrorCode};
use serde_json::json;

use super::launch::{Spec, daemon_refusal, refusal, split_variants};
use super::model::{Estimate, Presets, parse};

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
fn launch_params() {
    assert_eq!(
        Spec::Preset("quick".into()).params("t_1"),
        json!({"taskId": "t_1", "preset": "quick"})
    );
    let custom = Spec::Custom {
        variants: vec!["opus:high".into()],
        verifier: Some("claude".into()),
        budget: 2.0,
    };
    assert_eq!(
        custom.params("t_1"),
        json!({"taskId": "t_1", "variants": ["opus:high"], "budgetUsd": 2.0, "verifier": "claude"})
    );
}

#[test]
fn refuses_over_budget_or_over_the_allowance() {
    let p = presets();
    let est = |t: f64| Estimate {
        total_usd: Some(t),
        ..Estimate::default()
    };
    let quick = Spec::Preset("quick".into());
    assert_eq!(refusal(&quick, Some(&p), &est(0.5)), None);
    assert_eq!(
        refusal(&quick, Some(&p), &est(1.2)).as_deref(),
        Some("预估 ~$1.20 超过预算 $1.00，不跑")
    );
    // deep's budget is 5 and only 1.5 is left today, even if the estimate is small.
    let deep = Spec::Preset("deep".into());
    assert_eq!(
        refusal(&deep, Some(&p), &est(0.5)).as_deref(),
        Some("24 小时内的试验额度只剩 $1.50，这次要 $5.00，不跑")
    );
    // No history and no presets read: nothing to refuse on.
    assert_eq!(refusal(&quick, None, &Estimate::default()), None);
}

#[test]
fn typed_variants() {
    assert_eq!(
        split_variants("opus:high， sonnet,haiku"),
        Ok(vec!["opus:high".into(), "sonnet".into(), "haiku".into()])
    );
    assert!(split_variants("  ").is_err());
    assert!(split_variants("a b c d e").is_err());
    assert_eq!(
        split_variants("opus:high:x"),
        Err("看不懂「opus:high:x」：写成 模型 或 模型:effort".into())
    );
}

#[test]
fn daily_cap_refusal_has_its_own_words() {
    let mut e = CaptainError::new(ErrorCode::Conflict, "over");
    e.body.data = Some(json!({"reason": "daily_budget", "remainingUsd": 0.25}));
    assert_eq!(
        daemon_refusal(&e),
        "24 小时内的试验额度用完了（还剩 $0.25），不跑"
    );
    let other = CaptainError::new(ErrorCode::Conflict, "not a leaf");
    assert_eq!(daemon_refusal(&other), "daemon 不让跑：not a leaf");
}
