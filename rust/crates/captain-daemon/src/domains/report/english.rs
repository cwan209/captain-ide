//! English for the fixed labels `build` gives segments, for a report asked for in English
//! (`lang: "en"`, 1.36.0). Labels that come from the session (a command, a file) pass unchanged.

use super::model::ReportRun;

const FIXED: &[(&str, &str)] = &[
    ("启动 agent", "Starting the agent"),
    (
        "工作中（没读到会话日志，未细分）",
        "Working (no session log, not split)",
    ),
    ("空闲", "Idle"),
    (
        "做完了，等结束（验收、下一条消息）",
        "Done, waiting to end (acceptance, next message)",
    ),
];

/// What a merged label (`3 次模型回复（合并）`) counts, in English.
const KINDS: &[(&str, &str)] = &[
    ("模型回复", "model turns"),
    ("模型回复和工具调用", "model turns and tool calls"),
    ("工具调用", "tool calls"),
    ("子 agent", "subagent runs"),
    ("空闲", "idle stretches"),
    ("Captain 步骤", "Captain steps"),
    ("等人", "waits on a person"),
];

#[must_use]
pub fn label(zh: &str) -> String {
    if let Some((_, en)) = FIXED.iter().find(|(z, _)| *z == zh) {
        return (*en).to_owned();
    }
    if let Some(q) = zh.strip_prefix("等人：") {
        return format!("Waiting on a person: {q}");
    }
    if let Some((n, what)) = zh
        .strip_suffix("（合并）")
        .and_then(|rest| rest.split_once(" 次"))
    {
        let what = KINDS
            .iter()
            .find(|(z, _)| *z == what)
            .map_or(what, |(_, e)| e);
        return format!("{n} × {what} (merged)");
    }
    zh.to_owned()
}

/// Every segment label of `run` in English.
pub fn run(run: &mut ReportRun) {
    for s in &mut run.segments {
        s.label = label(&s.label);
    }
}
