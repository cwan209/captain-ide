//! What the browser methods take and answer.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::session::TabInfo;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenParams {
    pub(super) url: String,
    pub(super) task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CheckParams {
    pub(super) page: String,
    pub(super) sizes: Option<Vec<String>>,
    pub(super) mockup: Option<String>,
    pub(super) hash: Option<String>,
    pub(super) task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct DoParams {
    pub(super) tab: String,
    pub(super) steps: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TaskOpt {
    pub(super) task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TaskReq {
    pub(super) task_id: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct TabParams {
    pub(super) tab: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShotParams {
    pub(super) tab: String,
    pub(super) out: Option<String>,
    pub(super) full_page: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum DialogAnswer {
    Accept,
    Cancel,
}

#[derive(Debug, Deserialize)]
pub(super) struct ClickParams {
    pub(super) tab: String,
    #[serde(rename = "ref")]
    pub(super) r: String,
    pub(super) dialog: Option<DialogAnswer>,
}

#[derive(Debug, Deserialize)]
pub(super) struct UploadParams {
    pub(super) tab: String,
    #[serde(rename = "ref")]
    pub(super) r: String,
    pub(super) files: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct TypeParams {
    pub(super) tab: String,
    #[serde(rename = "ref")]
    pub(super) r: String,
    pub(super) text: String,
    pub(super) submit: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct PressParams {
    pub(super) tab: String,
    pub(super) key: String,
    pub(super) shift: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResizeParams {
    pub(super) tab: String,
    pub(super) width: u32,
    pub(super) height: u32,
}

#[derive(Debug, Deserialize)]
pub(super) struct GotoParams {
    pub(super) tab: String,
    pub(super) url: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ConsoleParams {
    pub(super) tab: String,
    pub(super) since: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EvidenceParams {
    pub(super) tab: String,
    pub(super) note: Option<String>,
    pub(super) task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AllowParams {
    pub(super) task_id: String,
    pub(super) host: String,
    pub(super) remove: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct FrameParams {
    pub(super) tab: String,
    pub(super) after: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct InputParams {
    pub(super) tab: String,
    pub(super) event: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TabOut {
    pub(super) id: String,
    pub(super) root_task_id: String,
    pub(super) run_id: Option<String>,
    pub(super) url: String,
    pub(super) title: String,
    pub(super) opened_at: String,
}

#[derive(Debug, Serialize)]
pub(super) struct Acted {
    pub(super) url: String,
    pub(super) title: String,
}

pub(super) fn tab_out(root: &str, t: TabInfo) -> TabOut {
    TabOut {
        id: t.id,
        root_task_id: root.to_owned(),
        run_id: t.run_id,
        url: t.url,
        title: t.title,
        opened_at: t.opened_at,
    }
}
