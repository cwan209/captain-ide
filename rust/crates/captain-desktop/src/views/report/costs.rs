//! Where a report's money went (Luke 12/21): cold starts, caches written again, plan checks and
//! the work itself; cost by role; the context sessions carried and never used. Platform-free: the
//! GPUI side is `costs_view`.

use std::collections::BTreeMap;

use super::model::{Report, Run, role_name};
use crate::{t, tf};

/// What a stretch of money went on, in the order the bars draw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Startup,
    Rewarm,
    PlanCheck,
    Reread,
    Work,
}

impl Part {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Startup => t!("启动会话", "Starting sessions"),
            Self::Rewarm => t!("缓存过期重写", "Cache written again"),
            Self::PlanCheck => t!("计划检查", "Plan checks"),
            Self::Reread => t!("重读启动内容", "Opening prompt read again"),
            Self::Work => t!("干活和输出", "Work and output"),
        }
    }
}

fn reread(x: &Run) -> f64 {
    let parts = x.context.iter().flat_map(|c| &c.parts);
    parts.filter_map(|p| p.carry_usd).sum()
}

/// One run's money by part, parts that cost nothing left out. A daemon older than 1.34.0 gives no
/// detail: all of it is work then.
#[must_use]
pub fn run_parts(x: &Run) -> Vec<(Part, f64)> {
    let whole = x.totals.cost_usd.max(0.0);
    let startup = x.startup.as_ref().and_then(|s| s.cost_usd).unwrap_or(0.0);
    let rewarm = x.rewarm.as_ref().and_then(|s| s.cost_usd).unwrap_or(0.0);
    let mut left = whole;
    let mut out = Vec::new();
    for (part, usd) in [
        (Part::Startup, startup),
        (Part::Rewarm, rewarm),
        (Part::Reread, reread(x)),
        (Part::Work, f64::INFINITY),
    ] {
        // The parts are estimates: together they never take more than the run cost.
        let usd = usd.clamp(0.0, left);
        left -= usd;
        if usd > 0.0 {
            out.push((part, usd));
        }
    }
    out
}

/// One slice of the money bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Slice {
    pub part: Part,
    pub label: String,
    pub usd: f64,
    pub frac: f64,
    pub note: String,
}

fn frac(part: f64, whole: f64) -> f64 {
    if whole > 0.0 {
        (part / whole).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// `42%`.
#[must_use]
pub fn pct(f: f64) -> String {
    format!("{:.0}%", f * 100.0)
}

fn sum(r: &Report, f: impl Fn(&Run) -> Option<f64>) -> f64 {
    r.runs.iter().filter_map(f).sum()
}

/// The tree's cost and plan checks added up.
#[must_use]
pub fn total(r: &Report) -> f64 {
    sum(r, |x| Some(x.totals.cost_usd)) + r.planning.as_ref().map_or(0.0, |p| p.cost_usd)
}

/// Cold starts, caches written again, plan checks, then the rest; empty when nothing was spent or
/// the daemon is older than 1.34.0.
#[must_use]
pub fn breakdown(r: &Report) -> Vec<Slice> {
    let whole = total(r);
    if whole <= 0.0 || r.runs.iter().all(|x| x.startup.is_none()) {
        return Vec::new();
    }
    let startup = sum(r, |x| x.startup.as_ref().and_then(|s| s.cost_usd));
    let rewarm = sum(r, |x| x.rewarm.as_ref().and_then(|s| s.cost_usd));
    let plan = r.planning.as_ref().map_or(0.0, |p| p.cost_usd);
    let sessions = r.runs.iter().filter(|x| x.startup.is_some()).count();
    // Of what the first requests read, the share another session had already cached.
    let (hit, sent) = r
        .runs
        .iter()
        .filter_map(|x| x.startup.as_ref())
        .fold((0u64, 0u64), |(h, a), s| {
            (h + s.tokens.cache_read, a + s.tokens.read())
        });
    #[allow(clippy::cast_precision_loss)]
    let cached = pct(frac(hit as f64, sent as f64));
    let again: f64 = r.runs.iter().map(reread).sum();
    let calls: u64 = r
        .runs
        .iter()
        .filter_map(|x| x.rewarm.as_ref())
        .map(|w| w.calls)
        .sum();
    let mut out = vec![Slice {
        part: Part::Startup,
        label: Part::Startup.name().into(),
        usd: startup,
        frac: frac(startup, whole),
        note: tf!(
            "{sessions} 个会话的第一次请求；其中 {cached} 的内容已在缓存里",
            "First request of {sessions} sessions; {cached} of it was already cached"
        ),
    }];
    if rewarm > 0.0 {
        out.push(Slice {
            part: Part::Rewarm,
            label: Part::Rewarm.name().into(),
            usd: rewarm,
            frac: frac(rewarm, whole),
            note: tf!(
                "{calls} 次请求前缓存已过期，上下文重写了一遍",
                "{calls} requests found the cache expired and wrote the context again"
            ),
        });
    }
    if plan > 0.0 {
        out.push(Slice {
            part: Part::PlanCheck,
            label: Part::PlanCheck.name().into(),
            usd: plan,
            frac: frac(plan, whole),
            note: t!("动工前检查计划", "Checking the plan before work").into(),
        });
    }
    if again > 0.0 {
        out.push(Slice {
            part: Part::Reread,
            label: Part::Reread.name().into(),
            usd: again,
            frac: frac(again, whole),
            note: t!(
                "之后每次请求从缓存再读一遍启动时的上下文",
                "Every later request reads the opening prompt again from the cache"
            )
            .into(),
        });
    }
    let rest = (whole - startup - rewarm - plan - again).max(0.0);
    out.push(Slice {
        part: Part::Work,
        label: Part::Work.name().into(),
        usd: rest,
        frac: frac(rest, whole),
        note: t!(
            "读文件、命令输出、回复，以及之后每次请求重读它们",
            "Files, command output and replies, and reading them again on every request"
        )
        .into(),
    });
    out
}

/// Context carried and never used, across the tree, and its share of the cost.
#[must_use]
pub fn unused_total(r: &Report) -> Option<(f64, f64)> {
    let usd: f64 = r
        .runs
        .iter()
        .filter_map(|x| x.context.as_ref()?.unused_usd)
        .sum();
    (usd > 0.0).then(|| (usd, frac(usd, total(r))))
}

/// One part of the opening prompt that some sessions carried and never used.
#[derive(Debug, Clone, PartialEq)]
pub struct Unused {
    pub name: String,
    pub what: String,
    /// Sessions that carried it and did not use it, of the sessions that carried it.
    pub sessions: usize,
    pub of: usize,
    /// Summed over those sessions, as `usd` is.
    pub tokens: u64,
    pub usd: f64,
    /// Fewest and most skills listed, for a skill list.
    pub skills: (usize, usize),
    /// An MCP server's row holds its unused tools, behind an expand (Todo App v2, 12/21: one
    /// row per MCP tool made the list far too long).
    pub tools: Vec<Unused>,
}

/// `mcp__gmail__search` → `gmail`.
fn mcp_server(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("mcp__")?;
    rest.split_once("__").map(|(server, _)| server)
}

/// Each MCP server's unused tools folded into one row, the server's sums on it.
fn by_server(rows: Vec<Unused>) -> Vec<Unused> {
    let mut out = Vec::new();
    let mut servers: BTreeMap<String, Unused> = BTreeMap::new();
    for u in rows {
        let Some(server) = mcp_server(&u.name).map(str::to_owned) else {
            out.push(u);
            continue;
        };
        let g = servers.entry(server.clone()).or_insert_with(|| Unused {
            name: tf!("{server}（MCP）", "{server} (MCP)"),
            what: String::new(),
            sessions: 0,
            of: 0,
            tokens: 0,
            usd: 0.0,
            skills: (0, 0),
            tools: Vec::new(),
        });
        g.sessions = g.sessions.max(u.sessions);
        g.of = g.of.max(u.of);
        g.tokens += u.tokens;
        g.usd += u.usd;
        g.tools.push(u);
    }
    for mut g in servers.into_values() {
        let n = g.tools.len();
        g.what = tf!("{n} 个工具没调用过", "{n} tools never called");
        g.tools.sort_by(|a, b| b.usd.total_cmp(&a.usd));
        out.push(g);
    }
    out
}

/// Tools never called and skill lists with no skill used, the costliest first.
#[must_use]
pub fn unused(r: &Report) -> Vec<Unused> {
    let mut by: BTreeMap<(String, String), Unused> = BTreeMap::new();
    for c in r.runs.iter().filter_map(|x| x.context.as_ref()) {
        for p in c.parts.iter().filter(|p| p.used.is_some()) {
            let n = c.skills_listed.len();
            let e = by
                .entry((p.kind.clone(), p.name.clone()))
                .or_insert_with(|| Unused {
                    name: part_name(&p.name).to_owned(),
                    what: String::new(),
                    sessions: 0,
                    of: 0,
                    tokens: 0,
                    usd: 0.0,
                    skills: (n, n),
                    tools: Vec::new(),
                });
            e.of += 1;
            e.skills = (e.skills.0.min(n), e.skills.1.max(n));
            if p.used == Some(false) {
                e.sessions += 1;
                e.tokens += p.tokens;
                e.usd += p.start_usd.unwrap_or(0.0) + p.carry_usd.unwrap_or(0.0);
            }
        }
    }
    let out: Vec<Unused> = by
        .into_iter()
        .filter(|(_, u)| u.sessions > 0)
        .map(|((kind, _), mut u)| {
            u.what = match (kind.as_str(), u.skills) {
                ("tool", _) => t!("没调用过的工具", "Tool never called").to_owned(),
                (_, (a, b)) if a == b => tf!("列了 {a} 个，一个没用", "{a} listed, none used"),
                (_, (a, b)) => tf!("列了 {a}–{b} 个，一个没用", "{a}–{b} listed, none used"),
            };
            u
        })
        .collect();
    let mut out = by_server(out);
    out.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    out
}

/// One row of the cost-by-role table.
#[derive(Debug, Clone, PartialEq)]
pub struct RoleRow {
    pub label: String,
    pub runs: u64,
    pub usd: f64,
    pub estimate: bool,
    pub frac: f64,
    pub startup: f64,
    pub rewarm: f64,
}

#[must_use]
pub fn roles(r: &Report) -> Vec<RoleRow> {
    let whole = total(r);
    r.by_role
        .iter()
        .map(|g| RoleRow {
            label: if g.plan_check {
                t!("计划检查", "Plan check").to_owned()
            } else {
                role_name(&g.role).to_owned()
            },
            runs: g.runs,
            usd: g.cost_usd,
            estimate: g.cost_is_estimate,
            frac: frac(g.cost_usd, whole),
            startup: g.startup_usd,
            rewarm: g.rewarm_usd,
        })
        .collect()
}

/// A run whose opening prompt the report could split.
#[derive(Debug, Clone, PartialEq)]
pub struct RunContext {
    pub run_id: String,
    pub caption: String,
    pub tokens: u64,
    pub warm: bool,
    pub start: f64,
    pub unused: f64,
}

#[must_use]
pub fn run_contexts(r: &Report) -> Vec<RunContext> {
    r.runs
        .iter()
        .filter_map(|x| {
            let c = x.context.as_ref()?;
            let task = x
                .task_id
                .as_deref()
                .and_then(|id| r.task(id))
                .map_or("", |t| t.title.as_str());
            Some(RunContext {
                run_id: x.run_id.clone(),
                caption: format!("{} · {task}", role_name(&x.role)),
                tokens: c.tokens,
                warm: x.startup.as_ref().is_some_and(|s| s.warm),
                start: c.parts.iter().filter_map(|p| p.start_usd).sum(),
                unused: c.unused_usd.unwrap_or(0.0),
            })
        })
        .collect()
}

/// What a part of the opening prompt is, in the app's words.
#[must_use]
pub fn part_kind(kind: &str) -> &'static str {
    match kind {
        "tool" => t!("工具定义", "Tool definition"),
        "system" => t!("系统提示", "System prompt"),
        "role" => t!("Captain 角色提示", "Captain role prompt"),
        "attachment" => t!("附加内容", "Attachment"),
        "brief" => t!("任务说明", "Brief"),
        _ => t!("其它", "Other"),
    }
}

/// A part's name in the app's words; tool names stay as Claude Code spells them.
#[must_use]
pub fn part_name(name: &str) -> &str {
    match name {
        "skill list" => t!("skills 列表", "Skill list"),
        "sandbox rules" => t!("沙箱规则", "Sandbox rules"),
        "subagent list" => t!("子 agent 列表", "Subagent list"),
        "auto-mode rules" => t!("自动模式规则", "Auto-mode rules"),
        "deferred tool names" => t!("延迟加载的工具名", "Deferred tool names"),
        "MCP instructions" => t!("MCP 说明", "MCP instructions"),
        "hook context" => t!("hook 注入", "Hook context"),
        "Claude Code system prompt" => t!("Claude Code 系统提示", "Claude Code system prompt"),
        "Captain role prompt" => t!("Captain 角色提示", "Captain role prompt"),
        "brief" => t!("任务说明", "Brief"),
        "other reminders" => t!("其它提醒", "Other reminders"),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::report::model::Report;
    use serde_json::json;

    fn report() -> Report {
        let part = |kind: &str, name: &str, used: serde_json::Value, s: f64, c: f64| json!({"kind": kind, "name": name, "tokens": 1000, "startUsd": s, "carryUsd": c, "used": used});
        let ctx = |bash_used: bool| {
            json!({"tokens": 20000, "unusedUsd": 0.05, "skillsListed": ["pdf", "docx"], "skillsUsed": [],
                "parts": [part("tool", "Bash", json!(bash_used), 0.01, 0.01),
                          part("tool", "NotebookEdit", json!(false), 0.015, 0.0),
                          part("system", "Claude Code system prompt", json!(null), 0.02, 0.02),
                          part("attachment", "skill list", json!(false), 0.03, 0.01)]})
        };
        Report::parse(&json!({
            "rootId": "t_1", "tasks": [{"id": "t_1", "title": "minidb"}],
            "runs": [
                {"runId": "r_1", "taskId": "t_1", "role": "worker", "totals": {"costUsd": 1.0},
                 "startup": {"costUsd": 0.2, "warm": false}, "rewarm": {"calls": 2, "tokens": 9000, "costUsd": 0.1},
                 "context": ctx(true)},
                {"runId": "r_2", "taskId": "t_1", "role": "verifier", "totals": {"costUsd": 0.5},
                 "startup": {"costUsd": 0.1, "warm": true}, "context": ctx(false)}],
            "planning": {"costUsd": 0.5},
            "byRole": [{"role": "worker", "planCheck": false, "runs": 1, "costUsd": 1.0, "startupUsd": 0.2, "rewarmUsd": 0.1},
                       {"role": "leader", "planCheck": true, "runs": 1, "costUsd": 0.5}]
        }))
        .unwrap()
    }

    #[test]
    fn the_money_splits_into_cold_starts_rewrites_plan_checks_and_work() {
        let r = report();
        let b = breakdown(&r);
        let usd: Vec<f64> = b.iter().map(|s| s.usd).collect();
        assert_eq!(b.len(), 5);
        assert!((usd[0] - 0.3).abs() < 1e-9 && (usd[1] - 0.1).abs() < 1e-9);
        // Each session read 0.04 of its opening prompt again from the cache.
        assert!((usd[2] - 0.5).abs() < 1e-9 && (usd[3] - 0.08).abs() < 1e-9);
        assert!((usd[4] - 1.02).abs() < 1e-9, "{usd:?}");
        assert!((b.iter().map(|s| s.frac).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(b[0].note.contains('2'), "{}", b[0].note);
    }

    #[test]
    fn unused_parts_add_up_across_sessions_costliest_first() {
        let u = unused(&report());
        let names: Vec<(&str, usize, usize)> = u
            .iter()
            .map(|x| (x.name.as_str(), x.sessions, x.of))
            .collect();
        assert_eq!(
            names,
            [
                (part_name("skill list"), 2, 2),
                ("NotebookEdit", 2, 2),
                ("Bash", 1, 2)
            ]
        );
        assert!((u[0].usd - 0.08).abs() < 1e-9 && u[0].tokens == 2000);
        assert!(u[0].what.contains('2'), "{}", u[0].what);
        let (usd, share) = unused_total(&report()).unwrap();
        assert!((usd - 0.1).abs() < 1e-9 && (share - 0.05).abs() < 1e-9);
    }

    #[test]
    fn unused_mcp_tools_fold_into_one_row_per_server() {
        let part = |name: &str| json!({"kind": "tool", "name": name, "tokens": 500, "startUsd": 0.01, "carryUsd": 0.01, "used": false});
        let r = Report::parse(&json!({"rootId": "t_1", "runs": [{"runId": "r", "totals": {"costUsd": 1.0},
            "context": {"tokens": 2000, "parts": [part("mcp__gmail__search"), part("mcp__gmail__send"),
                part("mcp__jira__get"), part("Artifact")]}}]}))
        .unwrap();
        let u = unused(&r);
        let rows: Vec<(&str, usize)> = u.iter().map(|x| (x.name.as_str(), x.tools.len())).collect();
        assert_eq!(rows[0].1, 2, "{rows:?}");
        assert!(rows[0].0.starts_with("gmail"), "{rows:?}");
        assert!((u[0].usd - 0.04).abs() < 1e-9 && u[0].tokens == 1000);
        assert_eq!(u.len(), 3);
        assert!(u.iter().any(|x| x.name == "Artifact" && x.tools.is_empty()));
    }

    #[test]
    fn roles_name_plan_checks_apart_and_an_old_daemon_shows_nothing() {
        let r = roles(&report());
        assert_eq!(r.len(), 2);
        assert!((r[1].frac - 0.25).abs() < 1e-9);
        let old = Report::parse(
            &json!({"rootId": "t_1", "runs": [{"runId": "r", "totals": {"costUsd": 1.0}}]}),
        )
        .unwrap();
        assert!(breakdown(&old).is_empty());
        assert!(unused(&old).is_empty() && roles(&old).is_empty() && run_contexts(&old).is_empty());
    }
}
