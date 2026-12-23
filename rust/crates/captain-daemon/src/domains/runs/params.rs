//! What the `run.*` methods are called with.

use captain_core::RunRole;
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StartParams {
    pub(super) task_id: String,
    pub(super) role: Option<RunRole>,
    pub(super) brief: Option<String>,
    pub(super) model: Option<String>,
    pub(super) effort: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SignalParams {
    pub(super) event: String,
    pub(super) payload: Value,
    pub(super) at: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct HeartbeatParams {
    pub(super) note: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct SendParams {
    pub(super) id: String,
    pub(super) text: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct StopParams {
    pub(super) id: String,
    pub(super) force: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct TakeoverParams {
    pub(super) id: String,
    pub(super) on: bool,
}

#[derive(Debug, Deserialize)]
pub(super) struct IdParams {
    pub(super) id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CostParams {
    pub(super) task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ScreenParams {
    pub(super) id: String,
    pub(super) lines: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub(super) struct LogParams {
    pub(super) id: String,
    pub(super) offset: Option<u64>,
    pub(super) limit: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct KeyframeParams {
    pub(super) id: String,
    pub(super) at: u64,
}
