//! What the daemon answers about trials, parsed leniently, and the small labels drawn from it.

use super::{
    BTreeMap, CaptainError, Color, Cx, Deserialize, ErrorCode, Style, Value, dim, json, usd,
};

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Estimate {
    /// One per variant, in order; null where there is no history to go by.
    pub per_variant_usd: Vec<Option<f64>>,
    /// Null when no variant has history (`basis: none`).
    pub total_usd: Option<f64>,
    pub samples: u32,
    pub basis: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verify {
    pub commands: Option<String>,
    pub verdict: Option<String>,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffStat {
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Variant {
    pub variant: u32,
    pub model: String,
    pub effort: Option<String>,
    pub run: Option<String>,
    pub outcome: String,
    pub verify: Option<Verify>,
    pub cost_usd: Option<f64>,
    pub duration_sec: Option<f64>,
    pub turns: Option<u32>,
    pub asks: Option<u32>,
    pub diff: Option<DiffStat>,
    pub branch: Option<String>,
}

/// `trial.show`'s result, the §21.3 JSON.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct TrialView {
    pub trial: String,
    pub task: String,
    pub state: String,
    pub budget_usd: f64,
    pub spent_usd: f64,
    pub verifier: String,
    pub variants: Vec<Variant>,
    pub picked_variant: Option<u32>,
    pub pick_reason: Option<String>,
}

/// A row of `trial.list`: only what the tab needs to choose one.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TrialItem {
    pub id: String,
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Preset {
    pub variants: Vec<String>,
    pub verifier: Option<String>,
    pub budget_usd: Option<f64>,
}

/// `trial.presets`: the config's presets and what is left of today's allowance.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Presets {
    pub default_preset: Option<String>,
    pub presets: BTreeMap<String, Preset>,
    pub daily_budget_usd: Option<f64>,
    pub spent_today_usd: Option<f64>,
    pub remaining_usd: Option<f64>,
}

impl Presets {
    pub(super) fn default_name(&self) -> Option<String> {
        self.default_preset
            .clone()
            .filter(|p| self.presets.contains_key(p))
            .or_else(|| self.presets.keys().next().cloned())
    }
}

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
    pub(super) fn params(&self, task: &str) -> Value {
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
}

pub(super) fn leaf(cx: &Cx<'_>) -> bool {
    cx.data.children(cx.sel).next().is_none()
}

pub(super) fn parse<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, CaptainError> {
    serde_json::from_value(v).map_err(|e| CaptainError::new(ErrorCode::Internal, e.to_string()))
}

/// `opus:high`, or the model alone.
pub(super) fn model_effort(v: &Variant) -> String {
    match &v.effort {
        Some(e) if !e.is_empty() => format!("{}:{e}", v.model),
        _ => v.model.clone(),
    }
}

pub(super) fn outcome_label(o: &str) -> &'static str {
    match o {
        "running" => "运行中",
        "finished" => "完成",
        "failed" => "失败",
        "over_budget" => "超预算",
        "stopped" => "已停",
        "asked" => "等你",
        _ => "—",
    }
}

pub(super) fn state_label(s: &str) -> &'static str {
    match s {
        "running" => "运行中",
        "done" => "跑完了，待选",
        "stopped" => "已停",
        "picked" => "已选",
        _ => "—",
    }
}

/// `通过 12/12`, `部分 10/12`, `命令挂`, or `—` before the verifier has spoken.
/// The worker ended and the verify commands or the verifier are still at it: the daemon keeps
/// the outcome `running` until the verdict, but already gives the worker's time.
pub(super) fn verifying(var: &Variant) -> bool {
    var.outcome == "running" && var.duration_sec.is_some()
}

pub(super) fn verdict_label(v: Option<&Verify>) -> (String, Style) {
    let Some(v) = v else {
        return ("—".into(), dim());
    };
    if v.commands.as_deref() == Some("fail") {
        return ("命令挂".into(), Style::default().fg(Color::Yellow));
    }
    let count = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    match v.verdict.as_deref() {
        Some("pass") => (format!("通过{count}"), Style::default().fg(Color::Green)),
        Some("partial") => (format!("部分{count}"), Style::default().fg(Color::Yellow)),
        Some("fail") => (format!("不过{count}"), Style::default().fg(Color::Yellow)),
        _ => ("—".into(), dim()),
    }
}

/// `14m`, `52s`, `1h05`.
pub(super) fn duration(sec: Option<f64>) -> String {
    let Some(s) = sec else {
        return "—".into();
    };
    // Whole seconds are plenty for a column a few cells wide.
    let s = s.max(0.0).round();
    if s < 60.0 {
        format!("{s:.0}s")
    } else if s < 3600.0 {
        format!("{:.0}m", (s / 60.0).floor())
    } else {
        let m = (s / 60.0).floor();
        format!("{:.0}h{:02.0}", (m / 60.0).floor(), m % 60.0)
    }
}

pub(super) fn diff_label(d: Option<&DiffStat>) -> String {
    d.map_or_else(
        || "—".into(),
        |d| format!("{}f +{} −{}", d.files, d.insertions, d.deletions),
    )
}

/// The variant to suggest: the cheapest whose verdict passed (the rule §21.3 gives as an example).
pub(super) fn best(t: &TrialView) -> Option<u32> {
    t.variants
        .iter()
        .filter(|v| {
            v.outcome == "finished"
                && v.verify
                    .as_ref()
                    .is_some_and(|x| x.verdict.as_deref() == Some("pass"))
        })
        .min_by(|a, b| {
            a.cost_usd
                .unwrap_or(f64::MAX)
                .total_cmp(&b.cost_usd.unwrap_or(f64::MAX))
        })
        .map(|v| v.variant)
}

/// Variants typed as `opus:high, sonnet:medium` (commas or spaces).
pub(super) fn split_variants(s: &str) -> Vec<String> {
    s.split([',', ' ', '，'])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `tr_…1a2b3c4d`: the prefix and the last 8, as other ids are shown.
pub(super) fn short(id: &str) -> String {
    match id.split_once('_') {
        Some((p, rest)) if rest.len() > 8 => {
            format!("{p}_{}", rest.get(rest.len() - 8..).unwrap_or(rest))
        }
        _ => id.to_owned(),
    }
}

/// What the daemon's refusal means here; the daily cap has its own reason (§21.4, exit 7).
pub(super) fn daemon_refusal(e: &CaptainError) -> String {
    let data = e.body.data.as_ref();
    if data
        .and_then(|d| d.get("reason"))
        .and_then(Value::as_str)
        .is_some_and(|r| r == "daily_budget")
    {
        let left = data
            .and_then(|d| d.get("remainingUsd"))
            .and_then(Value::as_f64)
            .map_or(String::new(), |r| format!("（还剩 {}）", usd(r, false)));
        return format!("24 小时内的实验额度用完了{left}，不跑");
    }
    format!("daemon 不让跑：{}", e.body.message)
}
