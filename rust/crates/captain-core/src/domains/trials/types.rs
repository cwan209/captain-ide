//! What the trial commands take and give back.

use serde::{Deserialize, Serialize};

use crate::json as js;
use crate::model::{Size, TrialCommands, TrialOutcome, TrialState, VerdictResult};

/// One variant as the trial row lists it (wire `TrialVariant`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialVariantSpec {
    pub variant: i64,
    pub model: String,
    pub effort: Option<String>,
}

/// A trial as clients see it (wire `Trial`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trial {
    pub id: String,
    pub task_id: String,
    pub brief_hash: String,
    pub base_sha: String,
    pub variants: Vec<TrialVariantSpec>,
    #[serde(with = "js::num")]
    pub budget_usd: f64,
    pub verifier_model: String,
    pub state: TrialState,
    pub picked_variant: Option<i64>,
    pub pick_reason: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub ended_at: Option<String>,
}

/// One `trial_variants` row: where the variant runs and how it ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialVariantRow {
    pub trial_id: String,
    pub variant: i64,
    pub model: String,
    pub effort: Option<String>,
    pub branch: String,
    pub worktree_path: String,
    pub run_id: Option<String>,
    pub outcome: TrialOutcome,
    pub commands: Option<TrialCommands>,
    pub verdict: Option<VerdictResult>,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub verdict_summary: Option<String>,
    #[serde(default, with = "js::opt_num")]
    pub cost_usd: Option<f64>,
    #[serde(default, with = "js::opt_num")]
    pub duration_sec: Option<f64>,
    pub turns: Option<i64>,
    pub asks: i64,
    pub diff_files: Option<i64>,
    pub diff_insertions: Option<i64>,
    pub diff_deletions: Option<i64>,
    pub ended_at: Option<String>,
}

/// A trial with what only the daemon needs: the frozen brief and every variant's row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialFull {
    pub trial: Trial,
    pub brief_snapshot: String,
    pub picked_at: Option<String>,
    pub variants: Vec<TrialVariantRow>,
}

impl TrialFull {
    /// What the variants have cost so far.
    #[must_use]
    pub fn spent_usd(&self) -> f64 {
        self.variants.iter().filter_map(|v| v.cost_usd).sum()
    }

    #[must_use]
    pub fn variant(&self, n: i64) -> Option<&TrialVariantRow> {
        self.variants.iter().find(|v| v.variant == n)
    }
}

/// One `trial_results` row (§21.5): kept after the task is deleted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialResultRow {
    pub trial_id: String,
    pub variant: i64,
    pub task_id: String,
    pub model: String,
    pub effort: Option<String>,
    pub size: Option<Size>,
    pub outcome: TrialOutcome,
    pub verdict: Option<VerdictResult>,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    #[serde(default, with = "js::opt_num")]
    pub cost_usd: Option<f64>,
    #[serde(default, with = "js::opt_num")]
    pub duration_sec: Option<f64>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTrialVariant {
    pub model: String,
    pub effort: Option<String>,
    pub branch: String,
    pub worktree_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTrialParams {
    pub task_id: String,
    pub brief_snapshot: String,
    pub brief_hash: String,
    pub base_sha: String,
    pub budget_usd: f64,
    pub verifier_model: String,
    /// Numbered 1.. in this order.
    pub variants: Vec<NewTrialVariant>,
    /// A fresh trial id from the daemon (it names branches before this commits); generated when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantRunParams {
    pub trial_id: String,
    pub variant: i64,
    pub run_id: String,
}

/// A variant's result. `outcome` `asked` (or `running`) only updates the row; any other outcome
/// ends the variant.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantEndParams {
    pub trial_id: String,
    pub variant: i64,
    pub outcome: Option<TrialOutcome>,
    pub commands: Option<TrialCommands>,
    pub verdict: Option<VerdictResult>,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub verdict_summary: Option<String>,
    pub cost_usd: Option<f64>,
    pub duration_sec: Option<f64>,
    pub turns: Option<i64>,
    pub asks: Option<i64>,
    pub diff_files: Option<i64>,
    pub diff_insertions: Option<i64>,
    pub diff_deletions: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialIdParams {
    pub trial_id: String,
}

/// `trial_stop`: what the variants it closes had spent; a variant left out keeps its numbers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopTrialParams {
    pub trial_id: String,
    /// `outcome` is ignored: the trial stop decides it.
    #[serde(default)]
    pub usage: Vec<VariantEndParams>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickParams {
    pub trial_id: String,
    pub variant: i64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialListParams {
    pub task_id: Option<String>,
    pub state: Option<TrialState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrialResultsParams {
    /// ISO-8601 UTC; rows created at or after it.
    pub since: Option<String>,
    pub size: Option<Size>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrialOut {
    pub trial: TrialFull,
}
