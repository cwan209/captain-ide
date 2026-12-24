//! What the review and comment controls on the plan page send (TUI `review.rs`, `plan.rs`):
//! approve, send back, pick an option, plan check, comment, reply, resolve. Pure: the page sends
//! `call` through the store, then shows `ok` or [`refusal`].

use captain_protocol::CaptainError;
use serde_json::{Value, json};

use super::anchor::Quote;
use super::changed::{changed_in, seen};
use super::data::{PlanData, PlanNode, ReviewAsk, Thread};
use crate::views::{Call, failed};
use crate::{t, tf};

/// A plan Captain submitted carries this in its ask body (protocol `PLAN_REVIEW_SEND_BACK`); the
/// person's own plan does not, and has nobody to send it back to.
pub const SEND_BACK: &str = "Send it back to Quoll";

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

/// ⌘↵ on the bar: `plan.approve` on the tree as shown. The daemon refuses it when any of that
/// changed meanwhile: `root`'s own version says nothing about its subtasks and the plan's text.
#[must_use]
pub fn approve(d: &PlanData, root: &PlanNode) -> Action {
    action(
        t!("批准并开始", "Approve and start"),
        t!("已批准，开始按计划跑", "Approved; running the plan"),
        "plan.approve",
        json!({"id": root.id, "expectVersion": root.version, "seen": seen(d, &root.id)}),
    )
}

/// Whether t!("要求修改", "Request changes") can go to anyone: only a plan Captain submitted.
#[must_use]
pub fn can_send_back(ask: &ReviewAsk) -> bool {
    captain_protocol::renamed(&ask.body).contains(SEND_BACK)
}

/// t!("要求修改", "Request changes") with a note: the answer to the review, which the daemon sends to Captain. `None` for a
/// blank note or a plan nobody submitted for review.
#[must_use]
pub fn send_back(ask: &ReviewAsk, note: &str) -> Option<Action> {
    let note = note.trim();
    (can_send_back(ask) && !note.is_empty()).then(|| {
        action(
            t!("要求修改", "Request changes"),
            t!(
                "已打回，备注交给了写计划的 agent",
                "Sent back; your note went to the plan's writer"
            ),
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
            tf!("选方案「{}」", "Pick option “{}”", option.title),
            t!("已选这个方案", "Picked this option"),
            "plan.pick",
            json!({"id": option.id, "expectVersion": option.version}),
        )
    })
}

/// A second opinion on the split (#109).
#[must_use]
pub fn check(root: &PlanNode) -> Action {
    action(
        t!("计划检查", "Plan check"),
        t!(
            "计划检查开始了，查出的问题由负责人处理",
            "Plan check started; the leader deals with what it finds"
        ),
        "plan.check",
        json!({"id": root.id}),
    )
}

/// A comment on selected words. `None` when the body is blank.
#[must_use]
pub fn comment(q: &Quote, body: &str) -> Option<Action> {
    (!body.trim().is_empty()).then(|| {
        action(
            t!("评论", "Comment"),
            t!("评论已加", "Comment added"),
            "comment.add",
            q.params(body),
        )
    })
}

/// A comment on a whole plan tree node.
#[must_use]
pub fn comment_node(task: &str, body: &str) -> Option<Action> {
    let body = body.trim();
    (!body.is_empty()).then(|| {
        action(
            t!("评论", "Comment"),
            t!("评论已加", "Comment added"),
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
            t!("回复", "Reply"),
            t!("已回复", "Replied"),
            "comment.reply",
            json!({"threadId": thread.id, "body": body}),
        )
    })
}

/// Resolve an open thread, reopen a resolved one.
#[must_use]
pub fn toggle_resolved(thread: &Thread) -> Action {
    let (label, ok, method) = if thread.resolved() {
        (
            t!("重新打开", "Reopen"),
            t!("评论重新打开了", "Comment reopened"),
            "comment.reopen",
        )
    } else {
        (
            t!("解决", "Resolve"),
            t!("评论已解决", "Comment resolved"),
            "comment.resolve",
        )
    };
    action(label, ok, method, json!({"threadId": thread.id}))
}

/// A refusal in words: approve lists what each node lacks (TUI `review::refusal`), anything else
/// gives the daemon's message after the control's label.
#[must_use]
pub fn refusal(a: &Action, e: &CaptainError) -> String {
    if a.call.method == "plan.approve" && changed_in(e).is_some() {
        return t!(
            "没有批准：计划刚刚又改过。看过改动再批准",
            "Not approved: the plan has just changed. Look at what changed, then approve"
        )
        .into();
    }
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
                "no_brief" => t!("缺说明", "has no brief"),
                "no_acceptance" => t!("缺完成条件", "has no done-when"),
                "deadlock" => t!(
                    "依赖成环，永远开始不了",
                    "has a dependency loop and can never start"
                ),
                "parent_is_draft" => t!(
                    "上级计划还是草稿",
                    "has a parent plan that is still a draft"
                ),
                "unpicked_options" => t!("还有没选的拆分方案", "has split options not picked yet"),
                k => k,
            };
            let title = msg
                .strip_prefix('"')
                .and_then(|m| m.split_once('"'))
                .map(|(t, _)| t);
            title.map_or_else(|| what.to_owned(), |t| tf!("「{t}」{what}", "“{t}” {what}"))
        })
        .collect();
    tf!(
        "批准被拒：{}",
        "Approval refused: {}",
        parts.join(t!("；", "; "))
    )
}

/// A move or dependency the daemon refused because some task could never start (§5.2), in words:
/// the daemon names those tasks by their quoted titles; without any, the reason alone.
fn deadlock(label: &str, message: &str) -> String {
    let titles: Vec<String> = message
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|t| !t.is_empty())
        .map(|t| tf!("「{t}」", "“{t}”"))
        .collect();
    let who = if titles.is_empty() {
        t!("有任务", "A task").to_owned()
    } else {
        titles.join("")
    };
    tf!(
        "{label}失败：会卡死，{who}永远开始不了（上级要等子任务都做完，子任务就不能再等上级）",
        "{label} failed: it would deadlock; {who} could never start (a parent waits for all its subtasks, so a subtask can't wait for its parent)"
    )
}

#[cfg(test)]
#[path = "actions_tests.rs"]
pub(in crate::views::plan) mod tests;
