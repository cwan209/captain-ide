//! Text and lookups the tree tab shares: cost and verdict text, live runs, subtrees, refusals.

use captain_protocol::CaptainError;
use serde_json::Value;

use crate::panel::model::{Data, Node, Run};

/// Dollars as the TUI shows them: `~` marks an estimate; small amounts keep a third decimal.
#[must_use]
pub fn usd(amount: f64, estimate: bool) -> String {
    let s = if amount >= 100.0 {
        format!("{amount:.0}")
    } else if amount >= 0.1 {
        format!("{amount:.2}")
    } else {
        format!("{amount:.3}")
    };
    format!("{}${s}", if estimate { "~" } else { "" })
}

/// `花费 $0.25（本节点 $0.050，其余是子任务）`, or None when nothing was spent.
#[must_use]
pub fn cost_line(n: &Node) -> Option<String> {
    let b = &n.badges;
    if b.cost_usd <= 0.0 {
        return None;
    }
    let total = usd(b.cost_usd, b.cost_is_estimate);
    Some(if (b.own_cost_usd - b.cost_usd).abs() < 1e-9 {
        format!("花费 {total}")
    } else if b.own_cost_usd <= 0.0 {
        format!("花费 {total}（全在子任务）")
    } else {
        format!(
            "花费 {total}（本节点 {}，其余是子任务）",
            usd(b.own_cost_usd, b.cost_is_estimate)
        )
    })
}

pub(super) fn live(r: &Run) -> bool {
    // The protocol's terminal states (transitions.ts): an interrupted run has ended too.
    r.ended_at.is_none() && !matches!(r.state.as_str(), "exited" | "killed" | "interrupted")
}

pub(super) fn is_plan_check(r: &Run) -> bool {
    r.purpose.as_deref() == Some("plan_check")
}

/// A verifier is checking the node's work right now.
#[must_use]
pub fn is_verifying(d: &Data, n: &Node) -> bool {
    d.runs.values().any(|r| {
        r.task_id.as_deref() == Some(&n.id) && r.role == "verifier" && !is_plan_check(r) && live(r)
    })
}

pub(super) fn is_plan_checking(d: &Data, n: &Node) -> bool {
    d.runs
        .values()
        .any(|r| r.task_id.as_deref() == Some(&n.id) && is_plan_check(r) && live(r))
}

/// `PASS 2/2`, `FAIL 1/3 检查`.
#[must_use]
pub fn verdict_text(n: &Node) -> Option<String> {
    let v = n.verdict.as_ref()?;
    let score = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    let stage = if v.stage == "commands" && v.result != "pass" {
        " 检查"
    } else {
        ""
    };
    Some(format!("{}{score}{stage}", v.result.to_uppercase()))
}

/// The node's live run (the one a stop or rerun acts on).
pub(super) fn live_run<'a>(d: &'a Data, n: &Node) -> Option<&'a Run> {
    n.current_run_id
        .as_ref()
        .and_then(|id| d.runs.get(id))
        .filter(|r| live(r))
}

pub(super) fn subtree<'a>(d: &'a Data, id: &str) -> Vec<&'a Node> {
    let mut out = Vec::new();
    let mut stack = vec![id.to_owned()];
    while let Some(cur) = stack.pop() {
        if let Some(n) = d.node(&cur) {
            out.push(n);
        }
        stack.extend(
            d.nodes
                .iter()
                .filter(|n| n.parent_id.as_deref() == Some(cur.as_str()))
                .map(|n| n.id.clone()),
        );
    }
    out
}

/// Is `id` inside the subtree of `ancestor` (itself included)?
pub(super) fn is_under(d: &Data, id: &str, ancestor: &str) -> bool {
    let mut at = Some(id.to_owned());
    while let Some(cur) = at {
        if cur == ancestor {
            return true;
        }
        at = d.node(&cur).and_then(|n| n.parent_id.clone());
    }
    false
}

/// task.addDep / task.move refusals in the TUI's words.
#[must_use]
pub fn dep_refusal(e: &CaptainError, verb: &str) -> String {
    let msg = &e.body.message;
    if msg.contains("deadlock") {
        format!("{verb}：会卡死，上级要等子任务都做完，子任务就不能再等上级")
    } else if msg.contains("cycle") {
        format!("{verb}：依赖会绕成一圈，谁都开始不了")
    } else if msg.contains("under itself") || msg.contains("own subtree") {
        format!("{verb}：不能移到它自己或它的子任务下面")
    } else {
        format!("{verb}：{msg}")
    }
}

/// Multi-line text in the one-line prompt: line breaks show as ⏎ and come back on save.
pub(super) fn to_line(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', " ⏎ ")
}

pub(super) fn from_line(text: &str) -> String {
    text.split('⏎')
        .map(|l| l.trim_matches(' '))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn delete_summary(r: &Value) -> String {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    let len = |k: &str| r.get(k).and_then(Value::as_array).map_or(0, Vec::len);
    let mut warn = Vec::new();
    if len("dirtyWorktrees") > 0 {
        warn.push(format!("{} 个工作区有未提交改动", len("dirtyWorktrees")));
    }
    if len("unmergedBranches") > 0 {
        warn.push(format!("{} 个分支未合并", len("unmergedBranches")));
    }
    if len("openPrs") > 0 {
        warn.push(format!("{} 个 PR 还开着", len("openPrs")));
    }
    let place = match (
        r.get("repo").and_then(Value::as_str),
        r.get("dir").and_then(Value::as_str),
    ) {
        (Some(repo), _) => format!("（仓库 {repo}）"),
        (None, Some(dir)) => format!("（无仓库，目录 {dir}）"),
        _ => String::new(),
    };
    let warn = if warn.is_empty() {
        String::new()
    } else {
        format!("；注意：{}", warn.join("，"))
    };
    format!(
        "会删掉 {} 个任务{place}、{} 个 run 和它们的日志{warn}",
        n("tasks"),
        n("runs")
    )
}
