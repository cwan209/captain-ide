//! The selected node's detail under the tree list: what the TUI's `detail_lines` says, as data the
//! GPUI view lays out (title, meta, schedule, dependencies, evidence, run, cost, brief, acceptance).

use super::menu::is_live;
use crate::store::model::{Ask, Data, Node, Run, usd};
use crate::views::status::Status;
use crate::{t, tf};

/// The void ask's marker (verify/service.rs; both wordings end like this).
const VOID: &str = "verdict is void.";

/// How the evidence line reads. A failed check is shown, not asked: its Needs-you card is the red
/// one, so `Bad` is a neutral warning, never red.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Checking,
    Pass,
    Bad,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub title: String,
    pub status: Status,
    /// `PASS 2/2 · 草稿 · sonnet · high · 大小 M · 1/3 · $0.25 · 仓库 x`.
    pub meta: String,
    /// `批次 2 · 关键`, for a subtask the scheduler placed.
    pub wave: Option<String>,
    /// Titles of the tasks it waits on, and of those waiting on it.
    pub waits: Vec<String>,
    pub holds: Vec<String>,
    pub evidence: Option<(Evidence, String)>,
    /// `执行者 · sonnet`, plus whether the person has its keyboard. Its state is the status's
    /// (#599: one state word per thing).
    pub run: Option<String>,
    pub cost: Option<String>,
    /// A draft's alternative splits waiting for a pick.
    pub options: usize,
    pub brief: String,
    pub acceptance: String,
}

fn is_void(a: &Ask) -> bool {
    a.state == "open" && a.body.contains(VOID)
}

/// A verdict whose worktree changed under the check reads void, not PASS (#304).
fn voided(d: &Data, id: &str) -> bool {
    d.asks()
        .any(|a| a.task_id.as_deref() == Some(id) && is_void(a))
}

fn is_plan_check(r: &Run) -> bool {
    r.purpose.as_deref() == Some("plan_check")
}

fn checking(d: &Data, n: &Node, plan: bool) -> bool {
    d.runs.values().any(|r| {
        r.task_id.as_deref() == Some(&n.id)
            && is_live(r)
            && if plan {
                is_plan_check(r)
            } else {
                r.role == "verifier" && !is_plan_check(r)
            }
    })
}

/// The agent's role as the person reads it.
#[must_use]
pub fn role_name(role: &str) -> &str {
    match role {
        "leader" => t!("负责人", "Leader"),
        "worker" => t!("执行者", "Worker"),
        "verifier" => t!("验收者", "Verifier"),
        "captain" => "Captain",
        other => other,
    }
}

/// `PASS 2/2`, `FAIL 1/3 检查`, or the void wording.
fn verdict(d: &Data, n: &Node) -> Option<String> {
    if voided(d, &n.id) {
        return Some(
            t!(
                "验收作废（验收时工作区变了）",
                "Verification void (the worktree changed during the check)"
            )
            .into(),
        );
    }
    let got = n.verdict.as_ref()?;
    let score = match (got.passed, got.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    let stage = if got.stage == "commands" && got.result != "pass" {
        t!(" 检查", " checks")
    } else {
        ""
    };
    Some(format!("{}{score}{stage}", got.result.to_uppercase()))
}

/// The meta line, as the TUI's `meta_of`.
#[must_use]
pub fn meta(d: &Data, n: &Node) -> String {
    if n.is_option {
        return tf!(
            "方案 · {}",
            "Option · {}",
            n.brief.lines().next().unwrap_or("")
        );
    }
    let mut parts: Vec<String> = Vec::new();
    // A running check is the status's word (验收中) and the evidence line's, not the meta's.
    if !checking(d, n, false)
        && !checking(d, n, true)
        && let Some(v) = verdict(d, n)
    {
        parts.push(v);
    }
    if n.phase == "draft" {
        parts.push(t!("草稿", "draft").into());
    }
    // With a run, the run line names its agent and model; without, the planned model.
    if d.run_of(n).is_none() {
        parts.extend(n.model.clone());
    }
    parts.extend(n.effort.clone());
    if let Some(s) = &n.size {
        parts.push(tf!("大小 {s}", "size {s}"));
    }
    if n.badges.total > 0 {
        parts.push(format!("{}/{}", n.badges.done, n.badges.total));
    }
    if n.badges.cost_usd > 0.0 {
        parts.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    // Where a tree works, on its top-level task only: subtasks share it.
    if n.parent_id.is_none() {
        if n.no_repo {
            parts.push(t!("无仓库", "no repo").into());
        } else if let Some(r) = &n.repo {
            parts.push(tf!("仓库 {}", "repo {}", r.rsplit('/').next().unwrap_or(r)));
        }
    }
    parts.join(" · ")
}

/// `花费 $0.25（本节点 $0.050，其余是子任务）`, or None when nothing was spent.
#[must_use]
pub fn cost(n: &Node) -> Option<String> {
    let b = &n.badges;
    if b.cost_usd <= 0.0 {
        return None;
    }
    let total = usd(b.cost_usd, b.cost_is_estimate);
    Some(if (b.own_cost_usd - b.cost_usd).abs() < 1e-9 {
        tf!("花费 {total}", "cost {total}")
    } else if b.own_cost_usd <= 0.0 {
        tf!(
            "花费 {total}（全在子任务）",
            "cost {total} (all in subtasks)"
        )
    } else {
        tf!(
            "花费 {total}（本节点 {}，其余是子任务）",
            "cost {total} ({} here, the rest in subtasks)",
            usd(b.own_cost_usd, b.cost_is_estimate)
        )
    })
}

#[must_use]
pub fn detail(d: &Data, n: &Node) -> Detail {
    let title_of = |id: &str| d.node(id).map_or("?".to_owned(), |x| x.title.clone());
    // While a check runs the old verdict is hidden, so it is never read as the new one.
    let evidence = if checking(d, n, false) {
        Some((Evidence::Checking, t!("验收中…", "Verifying…").to_owned()))
    } else if checking(d, n, true) {
        Some((
            Evidence::Checking,
            t!(
                "计划检查中：意见会作为评论出现在各节点上",
                "Checking the plan: findings appear as comments on the nodes"
            )
            .to_owned(),
        ))
    } else {
        verdict(d, n).map(|v| {
            let bad = n.verdict.as_ref().is_some_and(|x| x.result != "pass") || voided(d, &n.id);
            (if bad { Evidence::Bad } else { Evidence::Pass }, v)
        })
    };
    let run = d.run_of(n).map(|r| {
        let state = if is_live(r) {
            ""
        } else {
            t!(" · 已结束", " · ended")
        };
        // Taken over = keys go to its terminal, not to Captain (#250).
        let mine = if r.taken_over && is_live(r) {
            t!(
                " · 你已接管：按键直接发给它",
                " · you took over: keys go straight to it"
            )
        } else {
            ""
        };
        let who = if is_plan_check(r) {
            t!("计划检查", "Plan check")
        } else {
            role_name(&r.role)
        };
        format!("{who} · {}{state}{mine}", r.model)
    });
    Detail {
        title: n.title.clone(),
        status: Status::of(d, n),
        meta: meta(d, n),
        wave: n.wave.filter(|_| n.parent_id.is_some()).map(|w| {
            let crit = if n.on_critical_path {
                t!(" · 关键", " · critical")
            } else {
                ""
            };
            tf!("批次 {}{crit}", "batch {}{crit}", w + 1)
        }),
        waits: d
            .deps
            .iter()
            .filter(|x| x.blocked_id == n.id)
            .map(|x| title_of(&x.blocker_id))
            .collect(),
        holds: d
            .deps
            .iter()
            .filter(|x| x.blocker_id == n.id)
            .map(|x| title_of(&x.blocked_id))
            .collect(),
        evidence,
        run,
        cost: cost(n),
        options: if n.phase == "draft" {
            d.children(&n.id).filter(|x| x.is_option).count()
        } else {
            0
        },
        brief: n.brief.trim().to_owned(),
        acceptance: n.acceptance.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests;
