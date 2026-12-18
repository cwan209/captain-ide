//! Sources (TECH_DESIGN §14.2–14.3): things the daemon polls, kept as snapshots, compared into typed
//! changes. A kind fetches a full list and says how items are keyed and compared; schedule, dedupe
//! and baseline are the generic layer's. Reacting to changes is the subscriptions domain's.

pub mod github_pr;
pub mod pr_status;

use serde::Serialize;
use serde_json::{Map, Value};

/// A typed change one poll found (protocol `ChangeSchema`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub kind: String,
    /// Same key, same fact: reported once per item.
    pub observation_key: String,
    pub summary: String,
    pub data: Map<String, Value>,
}

/// One item a poll returned.
#[derive(Debug, Clone, PartialEq)]
pub struct Polled {
    pub key: String,
    pub item: Value,
    /// Fast path: same version as last time → no detailed comparison.
    pub version: Option<String>,
}

/// What one `gh` call printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GhOutput {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}
