//! The report as `captain-client` reads it, and what the app calls the names in it. The view gives
//! each [`Kind`] its own colour, none of them red or green (those mean "needs you" and
//! "succeeded"); the line above the list names the one pointed at.

pub use captain_client::report::{Kind, Report, RoleCost, Run, Segment, Task, Tokens, Totals};

use crate::{t, tf};

/// The session-log parser labels in English; the few fixed forms read better in the UI's words.
#[must_use]
pub fn local_label(label: &str) -> String {
    if label == "waiting for input" {
        return t!("等输入", "Waiting for input").into();
    }
    if label == "waiting for subtasks" {
        return t!("等子任务", "Waiting for subtasks").into();
    }
    if let Some(text) = label.strip_prefix("reply: ") {
        return tf!("回复：{text}", "Reply: {text}");
    }
    if let Some(why) = label.strip_prefix("API error: ") {
        return tf!("API 出错：{why}", "API error: {why}");
    }
    if let Some(tools) = label.strip_prefix("→ ") {
        return tf!("调用 {tools}", "Calls {tools}");
    }
    label.to_owned()
}

#[must_use]
pub fn state_name(s: &str) -> &str {
    match s {
        "queued" => t!("排队中", "Queued"),
        "starting" => t!("启动中", "Starting"),
        "working" => t!("工作中", "Working"),
        "idle" => t!("空闲", "Idle"),
        "waiting_permission" => t!("等授权", "Awaiting permission"),
        "errored" => t!("出错", "Error"),
        "stuck" => t!("卡住", "Stuck"),
        "exited" => t!("已结束", "Ended"),
        "killed" => t!("被停止", "Stopped"),
        "interrupted" => t!("被中断", "Interrupted"),
        other => other,
    }
}

/// The run's role as the app says it; an unknown role shows as the daemon names it.
#[must_use]
pub fn role_name(s: &str) -> &str {
    match s {
        "captain" => "Captain",
        "leader" => t!("负责人", "Leader"),
        "worker" => t!("执行", "Worker"),
        "verifier" => t!("验收", "Verifier"),
        other => other,
    }
}
