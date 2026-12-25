//! The plan tab of the demo window: the real plan page (`views::plan::PlanPage`) over a fake store
//! that answers the page's reads with a fixed plan and keeps the comments it is sent, so driver
//! scripts and screenshots exercise the same code the app runs, without a daemon.

use std::cell::RefCell;
use std::rc::Rc;

use serde::Deserialize as _;
use serde_json::{Value, json};

use captain_protocol::CaptainError;

use crate::store::{Store, model::Data};

pub const ROOT: &str = "t_00000000000000000000000000000001";
pub(super) const AT: &str = "2026-12-20T00:00:00Z";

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
        "每次重试记一行日志，doctor 能列出最近的重试。\n\n```diff\n+log.push(Retry { method, attempt, at });\n```",
        "capi doctor 显示最近 10 次重试。",
        Some("haiku"),
        "S",
        1,
    ),
];

/// The plan in parts, and the text core makes of it (`plans/parts.rs`).
pub const PROSE: &str = r#"网络抖动时 capi 不再直接失败：最多重试 3 次；写操作不重试。

改 2 个文件 · 做完开一个草稿 PR

Problem: 网络断一两秒，正在跑的命令就直接报错，得自己再敲一遍。上周 214 条命令里有 11 条是这样失败的。

Today: 每条命令只问后台一次，没有回答就停下来报错。

```mermaid
flowchart LR
  cmd[敲一条命令] --> ask[问后台一次]
  ask -->|有回答| ok[显示结果]
  ask -->|断网| fail[报错，自己再敲]
```

After: 只读取内容的命令会等一下再问，最多三次；会改东西的命令还是只问一次。

```mermaid
flowchart LR
  cmd[敲一条命令] --> ask[问后台]
  ask -->|有回答| ok[显示结果]
  ask -->|断网| wait[等一下]
  wait -->|三次以内| ask
  wait -->|三次都不行| fail[报错]
```

Approach: 先做重试本身，同时列出哪些命令可以重试；重试能用了，再把每次重试记进日志，方便以后查。

Left out: 上传文件时的重试 · 改协议

### Decisions

To decide: 重试写在哪一层？

Background: 一条命令从命令行到后台要过三层代码，哪一层都能加重试。放得越靠里，管到的命令越多。

**放在 client 层**

所有命令都走这里，改一处就够，各个命令不用知道重试。

What it does: 发请求的那个函数外面包一层重试

For: 所有命令一次都有，以后新加的也有

Against: 哪些能重发要另外列一张表

Effort: 小，改 1 个文件

Subtasks: 不变，还是 3 个

`captain-client/src/control.rs`

```diff
 pub fn call(&self, method: &str, params: &Value) -> Reply {
-    let rx = self.start_call(method, params)?;
-    rx.recv().unwrap_or_else(|_| Err(closed()))
+    retry(policy_for(method), || {
+        let rx = self.start_call(method, params)?;
+        rx.recv().unwrap_or_else(|_| Err(closed()))
+    })
 }
```

Alternative: 每个命令自己重试

What it does: 每个命令里各写一段重试

For: 每个命令可以有自己的次数和间隔

Against: 二十多个命令都要改，新命令容易漏

Effort: 大，改二十多个文件

Subtasks: 「client 层加指数退避」拆成 4 个

```diff
 fn task_list(c: &Client) -> Reply {
-    c.call("task.list", &json!({}))
+    retry(3, || c.call("task.list", &json!({})))
 }
```

Alternative: 后台来重试

What it does: 命令先交给后台，由后台重发

For: 关掉终端也会继续重试

Against: 连不上后台时正好帮不上忙

Effort: 中，要改协议

Subtasks: 多 1 个：协议加一个新方法

**能重试的调用写成一张表**

一眼能看出哪些会重发，漏了的默认不重试。

`captain-client/src/retry.rs`

```rust
const SAFE: &[&str] = &["task.list", "task.show", "run.list"];

fn policy_for(method: &str) -> Policy {
    if SAFE.contains(&method) { Policy::Backoff(3) } else { Policy::Once }
}
```

Alternative: 按名字猜（get、list 开头的都重试）

```rust
fn policy_for(method: &str) -> Policy {
    let verb = method.rsplit('.').next().unwrap_or_default();
    if matches!(verb, "get" | "list" | "show") { Policy::Backoff(3) } else { Policy::Once }
}
```

### Risks

**同一件事做两遍**

表里混进了不该重试的调用，断网时会建出两个任务。

每一项都写明为什么可以重发，拿不准的不放进去。"#;

/// [`PROSE`] by part, as `plan.get` hands it over.
fn parts() -> Value {
    let block = |after: &str| {
        let (_, rest) = PROSE.split_once(after).unwrap_or_default();
        let code = rest.split_once("```").map_or("", |(_, r)| r);
        let code = code.split_once('\n').map_or("", |(_, r)| r);
        code.split_once("\n```").map_or("", |(c, _)| c)
    };
    json!({
        "goal": "网络抖动时 capi 不再直接失败：最多重试 3 次；写操作不重试。",
        "opening": {
            "problem": "网络断一两秒，正在跑的命令就直接报错，得自己再敲一遍。上周 214 条命令里有 11 条是这样失败的。",
            "today": {
                "text": "每条命令只问后台一次，没有回答就停下来报错。",
                "drawing": block("自己再敲"),
            },
            "after": {
                "text": "只读取内容的命令会等一下再问，最多三次；会改东西的命令还是只问一次。",
                "drawing": block("等一下"),
            },
            "approach": "先做重试本身，同时列出哪些命令可以重试；重试能用了，再把每次重试记进日志，方便以后查。",
            "leftOut": ["上传文件时的重试", "改协议"],
        },
        "facts": ["改 2 个文件", "做完开一个草稿 PR"],
        "decisions": [
            {
                "question": "重试写在哪一层？",
                "background": "一条命令从命令行到后台要过三层代码，哪一层都能加重试。放得越靠里，管到的命令越多。",
                "choice": "放在 client 层",
                "why": "所有命令都走这里，改一处就够，各个命令不用知道重试。",
                "details": {
                    "does": "发请求的那个函数外面包一层重试",
                    "pros": "所有命令一次都有，以后新加的也有",
                    "cons": "哪些能重发要另外列一张表",
                    "effort": "小，改 1 个文件",
                    "changes": "不变，还是 3 个",
                },
                "snippet": {
                    "lang": "diff", "path": "captain-client/src/control.rs",
                    "code": block("control.rs"),
                },
                "alternatives": [
                    {
                        "choice": "每个命令自己重试",
                        "does": "每个命令里各写一段重试",
                        "pros": "每个命令可以有自己的次数和间隔",
                        "cons": "二十多个命令都要改，新命令容易漏",
                        "effort": "大，改二十多个文件",
                        "changes": "「client 层加指数退避」拆成 4 个",
                        "snippet": {"lang": "diff", "code": block("拆成 4 个")},
                    },
                    {
                        "choice": "后台来重试",
                        "does": "命令先交给后台，由后台重发",
                        "pros": "关掉终端也会继续重试",
                        "cons": "连不上后台时正好帮不上忙",
                        "effort": "中，要改协议",
                        "changes": "多 1 个：协议加一个新方法",
                    },
                ],
            },
            {
                "choice": "能重试的调用写成一张表",
                "why": "一眼能看出哪些会重发，漏了的默认不重试。",
                "alternative": "按名字猜（get、list 开头的都重试）",
                "snippet": {
                    "lang": "rust", "path": "captain-client/src/retry.rs",
                    "code": block("retry.rs"),
                },
                "alternativeSnippet": {"lang": "rust", "code": block("按名字猜")},
            },
        ],
        "risks": [{
            "what": "同一件事做两遍",
            "consequence": "表里混进了不该重试的调用，断网时会建出两个任务。",
            "guard": "每一项都写明为什么可以重发，拿不准的不放进去。",
        }],
    })
}

/// A fake store answering the plan page's reads for [`ROOT`]; comments it is sent are kept and
/// listed back, so a new comment shows up as a card.
#[must_use]
pub fn store() -> Store {
    let mut s = Store::fake(known(nodes(), &tree_deps()));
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

/// The log is written by the retry of the first task.
fn tree_deps() -> Value {
    json!([{"blockerId": CHILDREN[0].0, "blockedId": CHILDREN[2].0}])
}

/// What the store knows of a plan's tasks: the tree beside the plan draws it.
pub(super) fn known(nodes: Vec<Value>, deps: &Value) -> Data {
    let nodes = nodes.into_iter();
    Data {
        nodes: nodes
            .filter_map(|n| serde_json::from_value(n).ok())
            .collect(),
        deps: Vec::deserialize(deps).unwrap_or_default(),
        ..Data::default()
    }
}

fn answer(method: &str, params: &Value, threads: &RefCell<Vec<Value>>) -> Value {
    match method {
        "task.tree" => json!({"nodes": nodes(), "deps": tree_deps()}),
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

pub(super) fn node(id: &str, parent: Option<&str>, title: &str) -> Value {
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
    lines.extend([String::new(), "## Plan".into(), String::new()]);
    sections.push(section(ROOT, "plan_prose", lines.len(), 0));
    lines.extend(PROSE.lines().map(str::to_owned));
    lines.extend([String::new(), "## Tasks".into()]);
    for (i, (id, title, brief, acceptance, ..)) in CHILDREN.into_iter().enumerate() {
        lines.push(String::new());
        let head = format!("### {} ", i + 1);
        sections.push(section(id, "title", lines.len(), head.len()));
        lines.push(format!("{head}{title}"));
        lines.push(String::new());
        sections.push(section(id, "brief", lines.len(), 0));
        lines.extend(brief.lines().map(str::to_owned));
        lines.push(String::new());
        // "验收：" is three UTF-16 units.
        sections.push(section(id, "acceptance", lines.len(), 3));
        lines.push(format!("验收：{acceptance}"));
    }
    json!({
        "plan": {"rootTaskId": ROOT, "prose": PROSE, "version": 1, "approvedAt": null,
                 "approvedBy": null, "parts": parts()},
        "markdown": lines.join("\n") + "\n",
        "sections": sections,
    })
}

pub(super) fn section(task: &str, field: &str, line: usize, col: usize) -> Value {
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
pub(super) fn thread(
    n: usize,
    task: &str,
    field: &str,
    quote: &str,
    comments: &[(&str, &str)],
) -> Value {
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

pub(super) fn review() -> Value {
    json!({
        "id": "a_00000000000000000000000000000001", "taskId": ROOT, "runId": null,
        "kind": "plan_review", "routeTo": "user", "author": "captain",
        "body": "计划写好了，请审核。\nSend it back to Quoll if it needs changes.",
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
