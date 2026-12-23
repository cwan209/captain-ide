//! Launching a trial (§21.3 "Eval"): what to run, its params, and why a launch must not run.
//! The dry-run estimate comes first; a trial over its budget or over what is left of the 24 h
//! allowance is refused here, before the daemon is asked.

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::labels::usd;
use super::model::{Estimate, Presets};
use crate::{t, tf};

/// §21.4: the daemon refuses more variants than this.
pub const MAX_VARIANTS: usize = 4;

/// What a launch runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Preset(String),
    Custom {
        variants: Vec<String>,
        verifier: Option<String>,
        budget: f64,
    },
}

impl Spec {
    /// What `t` ran, once more.
    #[must_use]
    pub fn again(t: &super::model::TrialView) -> Self {
        Self::Custom {
            variants: t.variants.iter().map(super::labels::model_effort).collect(),
            verifier: (!t.verifier.is_empty()).then(|| t.verifier.clone()),
            budget: t.budget_usd,
        }
    }

    /// `trial.start`'s params. The estimate is the same call as a dry run (a call option, not a
    /// param): no worktree, no spend.
    #[must_use]
    pub fn params(&self, task: &str) -> Value {
        match self {
            Self::Preset(name) => json!({"taskId": task, "preset": name}),
            Self::Custom {
                variants,
                verifier,
                budget,
            } => {
                let mut p = json!({"taskId": task, "variants": variants, "budgetUsd": budget});
                if let (Some(v), Some(o)) = (verifier, p.as_object_mut()) {
                    o.insert("verifier".into(), json!(v));
                }
                p
            }
        }
    }

    /// The budget it would spend: the one typed, else its preset's.
    #[must_use]
    pub fn budget(&self, presets: Option<&Presets>) -> Option<f64> {
        match self {
            Self::Custom { budget, .. } => Some(*budget),
            Self::Preset(n) => presets
                .and_then(|p| p.presets.get(n))
                .and_then(|p| p.budget_usd),
        }
    }
}

/// Variants typed as `opus:high, sonnet:medium` (commas, Chinese commas or spaces).
///
/// # Errors
/// The reason to show when the list is empty, too long or has a malformed item.
pub fn split_variants(s: &str) -> Result<Vec<String>, String> {
    let out: Vec<String> = s
        .split([',', ' ', '，', '、'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        // As a Chinese keyboard types it.
        .map(|x| x.replace('：', ":"))
        .collect();
    if out.is_empty() {
        return Err(t!(
            "至少写一个变体，比如 opus:high",
            "Write at least one variant, e.g. opus:high"
        )
        .into());
    }
    if out.len() > MAX_VARIANTS {
        return Err(tf!(
            "最多 {MAX_VARIANTS} 个变体，写了 {} 个",
            "At most {MAX_VARIANTS} variants, you wrote {}",
            out.len()
        ));
    }
    let ok = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if let Some(bad) = out.iter().find(|v| {
        let mut parts = v.splitn(2, ':');
        !parts.all(ok)
    }) {
        return Err(tf!(
            "看不懂「{bad}」：写成 模型 或 模型:思考力度",
            "Cannot read “{bad}”: write model or model:effort"
        ));
    }
    Ok(out)
}

/// Why a launch with this estimate must not run, if it must not.
#[must_use]
pub fn refusal(spec: &Spec, presets: Option<&Presets>, e: &Estimate) -> Option<String> {
    let budget = spec.budget(presets);
    if let (Some(b), Some(total)) = (budget, e.total_usd)
        && total > b
    {
        return Some(tf!(
            "预估 ~{} 超过预算 {}，不跑",
            "Estimate ~{} exceeds budget {}, not running",
            usd(total),
            usd(b)
        ));
    }
    let remaining = presets.and_then(|p| p.remaining_usd)?;
    // The budget is what the trial may spend: that much has to be left.
    let need = budget.or(e.total_usd)?;
    (need > remaining).then(|| {
        tf!(
            "24 小时内的评测额度只剩 {}，这次要 {}，不跑",
            "Only {} left of the 24-hour eval allowance and this needs {}, not running",
            usd(remaining),
            usd(need)
        )
    })
}

/// What the daemon's refusal means here; the daily cap has its own words (§21.4).
#[must_use]
pub fn daemon_refusal(e: &CaptainError) -> String {
    let data = e.body.data.as_ref();
    let reason = data.and_then(|d| d.get("reason")).and_then(Value::as_str);
    if reason == Some("cap_below_first_turn")
        && let Some(d) = data
        && let Some(model) = d.get("model").and_then(Value::as_str)
        && let Some(floor) = d.get("floorUsd").and_then(Value::as_f64)
    {
        let floor = usd(floor);
        return tf!(
            "预算太少：预算由几份平分，{model} 那份至少要 {floor}",
            "The budget is too small: it is split evenly, and {model} needs at least {floor}"
        );
    }
    if reason == Some("daily_budget") {
        let left = data
            .and_then(|d| d.get("remainingUsd"))
            .and_then(Value::as_f64)
            .map_or(String::new(), |r| tf!("（还剩 {}）", " ({} left)", usd(r)));
        return tf!(
            "24 小时内的评测额度用完了{left}，不跑",
            "The 24-hour eval allowance is used up{left}, not running"
        );
    }
    tf!(
        "没跑起来：{}",
        "Couldn't run it: {}",
        crate::views::problem::reason(e)
    )
}
