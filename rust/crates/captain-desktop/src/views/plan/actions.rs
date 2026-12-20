//! What the review and comment controls on the plan page send (TUI `review.rs`, `plan.rs`):
//! approve, send back, pick an option, plan check, comment, reply, resolve. Pure: the page sends
//! `call` through the store, then shows `ok` or [`refusal`].

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::anchor::Quote;
use super::data::{PlanNode, ReviewAsk, Thread};
use crate::views::{Call, failed};

/// A plan Captain submitted carries this in its ask body (protocol `PLAN_REVIEW_SEND_BACK`); the
/// person's own plan does not, and has nobody to send it back to.
pub const SEND_BACK: &str = "Send it back to Captain";

/// A control's daemon call with the words around it: `label` names it in a refusal, `ok` is the
/// notice on success, and a `confirm` item asks once more before `call` goes out (confirmed).
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub label: String,
    pub ok: String,
    pub call: Call,
    pub confirm: bool,
}

pub(super) fn action(
    label: impl Into<String>,
    ok: impl Into<String>,
    method: &'static str,
    params: Value,
) -> Action {
    Action {
        label: label.into(),
        ok: ok.into(),
        call: Call::new(method, params),
        confirm: false,
    }
}

/// ⌘↵ on the bar: `plan.approve` on the tree as shown (CAS on the root's version).
#[must_use]
pub fn approve(root: &PlanNode) -> Action {
    action(
        "批准并开始",
        "已批准，开始按计划跑",
        "plan.approve",
        json!({"id": root.id, "expectVersion": root.version}),
    )
}

/// Whether "要求修改" can go to anyone: only a plan Captain submitted.
#[must_use]
pub fn can_send_back(ask: &ReviewAsk) -> bool {
    ask.body.contains(SEND_BACK)
}

/// "要求修改" with a note: the answer to the review, which the daemon sends to Captain. `None` for a
/// blank note or a plan nobody submitted for review.
#[must_use]
pub fn send_back(ask: &ReviewAsk, note: &str) -> Option<Action> {
    let note = note.trim();
    (can_send_back(ask) && !note.is_empty()).then(|| {
        action(
            "要求修改",
            "已打回，备注发给了 Captain",
            "ask.answer",
            json!({"id": ask.id, "text": note}),
        )
    })
}

/// Keep one split option (#108); its siblings are dropped.
#[must_use]
pub fn pick(option: &PlanNode) -> Option<Action> {
    option.is_option.then(|| {
        action(
            format!("选方案「{}」", option.title),
            "已选这个方案",
            "plan.pick",
            json!({"id": option.id, "expectVersion": option.version}),
        )
    })
}

/// A second opinion on the split (#109).
#[must_use]
pub fn check(root: &PlanNode) -> Action {
    action(
        "计划检查",
        "计划检查开始了，意见会写成评论",
        "plan.check",
        json!({"id": root.id}),
    )
}

/// A comment on selected words. `None` when the body is blank.
#[must_use]
pub fn comment(q: &Quote, body: &str) -> Option<Action> {
    (!body.trim().is_empty()).then(|| action("评论", "评论已加", "comment.add", q.params(body)))
}

/// A comment on a whole plan tree node.
#[must_use]
pub fn comment_node(task: &str, body: &str) -> Option<Action> {
    let body = body.trim();
    (!body.is_empty()).then(|| {
        action(
            "评论",
            "评论已加",
            "comment.add",
            json!({"taskId": task, "field": "node", "body": body}),
        )
    })
}

#[must_use]
pub fn reply(thread: &Thread, body: &str) -> Option<Action> {
    let body = body.trim();
    (!body.is_empty()).then(|| {
        action(
            "回复",
            "已回复",
            "comment.reply",
            json!({"threadId": thread.id, "body": body}),
        )
    })
}

/// Resolve an open thread, reopen a resolved one.
#[must_use]
pub fn toggle_resolved(thread: &Thread) -> Action {
    let (label, ok, method) = if thread.resolved() {
        ("重新打开", "评论重新打开了", "comment.reopen")
    } else {
        ("解决", "评论已解决", "comment.resolve")
    };
    action(label, ok, method, json!({"threadId": thread.id}))
}

/// A refusal in words: approve lists what each node lacks (TUI `review::refusal`), anything else
/// gives the daemon's message after the control's label.
#[must_use]
pub fn refusal(a: &Action, e: &CaptainError) -> String {
    let problems = e
        .body
        .data
        .as_ref()
        .and_then(|d| d.get("problems"))
        .and_then(Value::as_array);
    let Some(problems) = problems.filter(|_| a.call.method == "plan.approve") else {
        if e.body.message.contains("deadlock") {
            return deadlock(&a.label, &e.body.message);
        }
        return failed(&a.label, e);
    };
    let parts: Vec<String> = problems
        .iter()
        .map(|p| {
            let kind = p.get("problem").and_then(Value::as_str).unwrap_or("");
            let msg = p.get("message").and_then(Value::as_str).unwrap_or("");
            let what = match kind {
                "no_brief" => "缺 brief",
                "no_acceptance" => "缺完成条件",
                "deadlock" => "依赖成环，永远开始不了",
                "parent_is_draft" => "上级计划还是草稿",
                "unpicked_options" => "还有没选的拆分方案",
                k => k,
            };
            let title = msg
                .strip_prefix('"')
                .and_then(|m| m.split_once('"'))
                .map(|(t, _)| t);
            title.map_or_else(|| what.to_owned(), |t| format!("「{t}」{what}"))
        })
        .collect();
    format!("批准被拒：{}", parts.join("；"))
}

/// A move or dependency the daemon refused because some task could never start (§5.2), in words:
/// the daemon names those tasks by their quoted titles; without any, the reason alone.
fn deadlock(label: &str, message: &str) -> String {
    let titles: Vec<String> = message
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|t| !t.is_empty())
        .map(|t| format!("「{t}」"))
        .collect();
    let who = if titles.is_empty() {
        "有任务".to_owned()
    } else {
        titles.join("")
    };
    format!("{label}失败：会卡死，{who}永远开始不了（上级要等子任务都做完，子任务就不能再等上级）")
}

#[cfg(test)]
#[path = "actions_tests.rs"]
pub(in crate::views::plan) mod tests;
