//! What the task commands take and give back.

use serde::{Deserialize, Serialize};

use crate::json;
use crate::model::{Size, Task, TaskDep, TaskIntent, TaskPhase, TaskVerify};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskCreateParams {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<TaskPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_per_subtask: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<TaskVerify>,
    /// A plan option (#108).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskResult {
    pub task: Task,
}

/// Fields a caller may change with `task.update`. `Some(None)` sets a nullable field to null.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<TaskIntent>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub effort: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub size: Option<Option<Size>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "json::double_option"
    )]
    pub repo: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_repo: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_per_subtask: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<TaskVerify>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateParams {
    pub id: String,
    pub expect_version: i64,
    pub patch: TaskPatch,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub task: Task,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveParams {
    pub id: String,
    pub expect_version: i64,
    pub new_parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetLeaderParams {
    pub id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddDepParams {
    pub blocker_id: String,
    pub blocked_id: String,
}

/// `task.addDep`: the second task waits until the first is done, or until its PR is merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockParams {
    #[serde(flatten)]
    pub dep: AddDepParams,
    #[serde(default)]
    pub until_merged: bool,
}

/// The tasks in `to` can start on what `id` handed on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandedOnParams {
    pub id: String,
    pub to: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddDepResult {
    pub dep: TaskDep,
    pub added: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveDepResult {
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogParams {
    pub id: String,
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdParams {
    pub id: String,
    /// Protocol fields the core does not use (`stopRuns`, `force`: the daemon acts on them). Kept
    /// so the idempotency hash covers the request as sent, as in TS.
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl IdParams {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            extra: serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveResult {
    pub archived: Vec<String>,
    pub asks_dismissed: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnarchiveResult {
    pub restored: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveParams {
    pub id: String,
    pub expect_version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<PlanSeen>,
}

/// What a person had in front of them when they approved (protocol 1.51.0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSeen {
    /// 0 when the task has no plan text; `None` when the client does not show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_version: Option<i64>,
    pub tasks: Vec<SeenTask>,
    pub deps: Vec<TaskDep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeenTask {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApproveResult {
    pub approved: Vec<String>,
    pub task: Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickResult {
    pub parent_id: String,
    pub kept: Vec<String>,
    pub dropped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteParams {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete_branches: Option<Vec<String>>,
    /// Also the lessons the person kept from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop_lessons: Option<bool>,
    /// Protocol fields the core does not use (`force`); see [`IdParams::extra`].
    #[serde(flatten, default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteRoot {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResult {
    pub root: DeleteRoot,
    pub tasks: i64,
    pub runs: i64,
    pub asks: i64,
    pub events_purged: i64,
    /// Run log files to remove; the daemon also derives keyframe dirs from them.
    pub log_paths: Vec<String>,
    /// Worktree directories still on disk; the cleanup job removes them (§5.9).
    pub worktrees: Vec<String>,
    pub cleanup_job_id: Option<String>,
    /// Lessons the person kept from it, dropped or not. Left out when there are none.
    #[serde(default, skip_serializing_if = "is_none")]
    pub lessons: i64,
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
const fn is_none(n: &i64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogResult {
    pub seq: i64,
}
