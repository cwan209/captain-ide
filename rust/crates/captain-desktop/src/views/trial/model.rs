//! What the daemon answers about trials (TECH_DESIGN §21, protocol 1.19.0 and 1.23.0), parsed
//! leniently: the same fields the TUI's trial tab reads, plus each variant's cap.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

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
    /// The verifier's one-line reason (1.32.0).
    pub summary: Option<String>,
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
    pub cap_usd: Option<f64>,
    pub over_cap: bool,
    pub duration_sec: Option<f64>,
    pub turns: Option<u32>,
    pub asks: Option<u32>,
    pub diff: Option<DiffStat>,
    pub branch: Option<String>,
}

/// The task's last verdict on its own work.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct BaseVerdict {
    pub verdict: String,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

/// `trial.show`'s `baseline` (1.32.0): the task's own work, shown as #0 beside the variants;
/// absent when the task has none past the trial's base.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Baseline {
    pub branch: String,
    pub sha: String,
    pub diff: DiffStat,
    pub verdict: Option<BaseVerdict>,
}

/// `trial.show`'s result.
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
    pub baseline: Option<Baseline>,
}

impl TrialView {
    /// Whether any variant can still be picked. Not when the task has its own work (`baseline`):
    /// a pick would replace it, so the daemon refuses every one and the trial only compares.
    #[must_use]
    pub fn pickable(&self) -> bool {
        self.picked_variant.is_none() && self.state != "running" && self.baseline.is_none()
    }

    /// Whether `v` can be picked: one that changed nothing has nothing to give the task.
    #[must_use]
    pub fn can_pick(&self, v: &Variant) -> bool {
        self.pickable() && v.diff.as_ref().is_none_or(|d| d.files > 0)
    }
}

/// A row of `trial.list`: enough to choose one and say when it ran.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct TrialItem {
    pub id: String,
    pub task_id: String,
    pub state: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Preset {
    pub variants: Vec<String>,
    pub verifier: Option<String>,
    pub budget_usd: Option<f64>,
}

/// `trial.presets`: the config's presets and what is left of the rolling 24 h allowance.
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
    /// The configured default when it exists, else the first by name.
    #[must_use]
    pub fn default_name(&self) -> Option<String> {
        self.default_preset
            .clone()
            .filter(|p| self.presets.contains_key(p))
            .or_else(|| self.presets.keys().next().cloned())
    }

    /// The default first, so choosing at once runs it; then the others by name.
    #[must_use]
    pub fn ordered(&self) -> Vec<String> {
        let default = self.default_name();
        default
            .iter()
            .cloned()
            .chain(
                self.presets
                    .keys()
                    .filter(|k| Some(*k) != default.as_ref())
                    .cloned(),
            )
            .collect()
    }
}

/// A `trial.stats` group: how a model·effort has done across past trials.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct StatGroup {
    pub model: String,
    pub effort: Option<String>,
    pub size: Option<String>,
    pub samples: u32,
    pub pass_rate: Option<f64>,
    pub avg_cost_usd: Option<f64>,
    pub avg_duration_sec: Option<f64>,
    pub low_sample: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Stats {
    pub groups: Vec<StatGroup>,
}

/// # Errors
/// When the value is not the shape asked for.
pub fn parse<T: for<'de> Deserialize<'de>>(v: &Value) -> Result<T, String> {
    T::deserialize(v).map_err(|e| e.to_string())
}

/// `trial.list` answers `{items: [...]}`.
#[must_use]
pub fn list_items(v: &Value) -> Vec<TrialItem> {
    v.get("items")
        .and_then(|i| parse::<Vec<TrialItem>>(i).ok())
        .unwrap_or_default()
}
