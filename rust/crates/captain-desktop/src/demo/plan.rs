//! The plan tab of the demo window: the real plan page (`views::plan::PlanPage`) over a fake store
//! that answers the page's reads with a fixed plan and keeps the comments it is sent, so driver
//! scripts and screenshots exercise the same code the app runs, without a daemon.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};

use captain_protocol::CaptainError;

use crate::store::{Store, model::Data};

pub const ROOT: &str = "t_00000000000000000000000000000001";
const AT: &str = "2026-12-20T00:00:00Z";

/// `(id, title, brief, acceptance, model, size, wave)` of the root's children, in order.
type Child = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
    u32,
);

const CHILDREN: [Child; 3] = [
    (
        "t_00000000000000000000000000000002",
        "client 层加指数退避",
        "在 Client::call 外面包一层重试，间隔 200ms 起翻倍。",
        "断网 2 秒再恢复，capi task list 成功。",
        Some("sonnet"),
        "M",
        0,
    ),
    (
        "t_00000000000000000000000000000003",
        "只重试幂等调用",
        "task.list、task.show 这类读调用才重试。",
        "写操作在断网时报错，不会重复提交。",
        None,
        "S",
        0,
    ),
    (
        "t_00000000000000000000000000000004",
        "重试日志接进 capi doctor",
        "每次重试记一行日志，doctor 能列出最近的重试。",
        "capi doctor 显示最近 10 次重试。",
        Some("haiku"),
        "S",
        1,
    ),
];

pub const PROSE: &str =
    "网络抖动时 capi 不要直接失败。先在 client 层加指数退避，最多重试 3 次；写操作不重试。";

/// A fake store answering the plan page's reads for [`ROOT`]; comments it is sent are kept and
/// listed back, so a new comment shows up as a card.
#[must_use]
pub fn store() -> Store {
    let mut s = Store::fake(Data::default());
    let threads = Rc::new(RefCell::new(vec![thread(
        1,
        ROOT,
        "plan_prose",
        "写操作不重试",
        &[
            ("user", "PUT 也算幂等吧？"),
            ("captain", "按 RFC 算，但这里先保守。"),
        ],
    )]));
    s.answer_with(move |method, params| Ok::<_, CaptainError>(answer(method, params, &threads)));
    s
}

fn answer(method: &str, params: &Value, threads: &RefCell<Vec<Value>>) -> Value {
    match method {
        "task.tree" => json!({"nodes": nodes(), "deps": []}),
        "plan.get" => doc(),
        "comment.list" => json!({"threads": *threads.borrow()}),
        "ask.list" => json!({"items": [review()], "nextCursor": null}),
        "run.list" => json!({"items": [], "nextCursor": null}),
        "system.status" => json!({
            "protocol": "1.28.0", "buildHash": "demo", "daemonEpoch": 1, "phase": "ready",
            "pid": 1, "startedAt": AT, "liveRuns": 0, "defaultModel": "haiku",
        }),
        "comment.add" => {
            let mut all = threads.borrow_mut();
            let n = all.len() + 1;
            let s = |k: &str| params[k].as_str().unwrap_or_default().to_owned();
            let mut t = thread(
                n,
                &s("taskId"),
                &s("field"),
                &s("quote"),
                &[("user", &s("body"))],
            );
            t["prefix"] = json!(s("prefix"));
            t["suffix"] = json!(s("suffix"));
            all.push(t);
            json!({})
        }
        "plan.approve" => {
            let mut root = node(ROOT, None, "给 capi 加重试");
            for k in [
                "displayState",
                "ready",
                "wave",
                "onCriticalPath",
                "currentRunId",
                "childCount",
                "verdict",
                "badges",
            ] {
                root.as_object_mut().map(|o| o.remove(k));
            }
            json!({"task": root, "approved": [ROOT]})
        }
        _ => json!({}),
    }
}

fn node(id: &str, parent: Option<&str>, title: &str) -> Value {
    json!({
        "id": id, "parentId": parent, "ord": 0, "title": title, "brief": "", "acceptance": "",
        "phase": "draft", "intent": "todo", "archivedAt": null, "model": null, "effort": null,
        "size": null, "leaderRunId": null, "pickedRunId": null, "repo": null, "isOption": false,
        "noRepo": true, "version": 3, "createdAt": AT, "updatedAt": AT, "displayState": "draft",
        "ready": false, "wave": null, "onCriticalPath": false, "currentRunId": null,
        "childCount": 0, "verdict": null,
        "badges": {"total": 0, "done": 0, "running": 0, "failed": 0, "asksForUser": 0,
                   "costUsd": 0, "costIsEstimate": false, "ownCostUsd": 0},
    })
}

fn nodes() -> Vec<Value> {
    let mut root = node(ROOT, None, "给 capi 加重试");
    root["childCount"] = json!(CHILDREN.len());
    let mut all = vec![root];
    for (i, (id, title, brief, acceptance, model, size, wave)) in CHILDREN.into_iter().enumerate() {
        let mut n = node(id, Some(ROOT), title);
        n["ord"] = json!(i);
        n["brief"] = json!(brief);
        n["acceptance"] = json!(acceptance);
        n["model"] = json!(model);
        n["size"] = json!(size);
        n["wave"] = json!(wave);
        all.push(n);
    }
    all
}

/// The demo's PLAN.md, for tests that find a phrase's source offset in it.
#[must_use]
pub fn markdown() -> String {
    doc()["markdown"].as_str().unwrap_or_default().to_owned()
}

/// PLAN.md as core lays it out, with each field's (line, col) so comments anchor.
fn doc() -> Value {
    let mut lines = vec![format!("# {}", "给 capi 加重试")];
    let mut sections = vec![section(ROOT, "title", 0, 2)];
    lines.extend([String::new(), "## 计划".into(), String::new()]);
    sections.push(section(ROOT, "plan_prose", lines.len(), 0));
    lines.extend([PROSE.into(), String::new(), "## 子任务".into()]);
    for (i, (id, title, brief, acceptance, ..)) in CHILDREN.into_iter().enumerate() {
        lines.push(String::new());
        let head = format!("### {} ", i + 1);
        sections.push(section(id, "title", lines.len(), head.len()));
        lines.push(format!("{head}{title}"));
        lines.push(String::new());
        sections.push(section(id, "brief", lines.len(), 0));
        lines.push(brief.into());
        lines.push(String::new());
        // "验收：" is three UTF-16 units.
        sections.push(section(id, "acceptance", lines.len(), 3));
        lines.push(format!("验收：{acceptance}"));
    }
    json!({
        "plan": {"rootTaskId": ROOT, "prose": PROSE, "version": 1, "approvedAt": null,
                 "approvedBy": null},
        "markdown": lines.join("\n") + "\n",
        "sections": sections,
    })
}

fn section(task: &str, field: &str, line: usize, col: usize) -> Value {
    json!({"taskId": task, "field": field, "line": line, "col": col})
}

fn field_text(task: &str, field: &str) -> String {
    if field == "plan_prose" {
        return PROSE.into();
    }
    let n = nodes()
        .into_iter()
        .find(|n| n["id"] == task)
        .unwrap_or_default();
    n[field].as_str().unwrap_or_default().to_owned()
}

/// A thread whose anchor (UTF-16, as core stores it) is the quote's first place in its field.
fn thread(n: usize, task: &str, field: &str, quote: &str, comments: &[(&str, &str)]) -> Value {
    let id = format!("ct_{n:032x}");
    let text = field_text(task, field);
    let anchor = (!quote.is_empty())
        .then(|| text.find(quote))
        .flatten()
        .map(|at| {
            let start = text[..at].encode_utf16().count();
            json!({"start": start, "end": start + quote.encode_utf16().count()})
        });
    json!({
        "id": id, "taskId": task, "rootId": ROOT, "field": field, "quote": quote, "prefix": "",
        "suffix": "", "state": "open", "label": null, "anchor": anchor, "createdAt": AT,
        "updatedAt": AT,
        "comments": comments.iter().enumerate().map(|(i, (who, body))| json!({
            "id": format!("c_{:016x}{i:016x}", n), "threadId": id, "author": who, "body": body,
            "createdAt": AT,
        })).collect::<Vec<_>>(),
    })
}

fn review() -> Value {
    json!({
        "id": "a_00000000000000000000000000000001", "taskId": ROOT, "runId": null,
        "kind": "plan_review", "routeTo": "user", "author": "captain",
        "body": "计划写好了，请审核。\nSend it back to Captain if it needs changes.",
        "answer": null, "decisionWikiId": null, "state": "open", "createdAt": AT,
        "answeredAt": null, "closedBy": null, "closeReason": null,
    })
}

#[cfg(test)]
mod tests {
    use captain_protocol::Api;

    use super::*;

    #[test]
    fn every_answer_passes_the_snapshot() {
        let threads = RefCell::new(Vec::new());
        let api = Api::get().unwrap_or_else(|e| unreachable!("{e}"));
        for m in [
            "task.tree",
            "plan.get",
            "comment.list",
            "ask.list",
            "run.list",
            "plan.approve",
        ] {
            let v = answer(m, &json!({}), &threads);
            api.check_result(m, &v)
                .unwrap_or_else(|e| unreachable!("{m}: {e}"));
        }
    }
}
