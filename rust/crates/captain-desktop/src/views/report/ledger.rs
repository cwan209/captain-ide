//! The report read as a ledger (Luke's pick 12/21, design A): a sentence that says what happened,
//! four headline figures, where the working time went, and a table of tasks and runs with what each
//! cost. Idle time is left out of the shares by default: most of it is a leader waiting for its
//! subtasks, which is how a tree runs, not time to win back.

use std::collections::{HashMap, HashSet};

use super::fmt::{count, dur, money, pct, tokens};
use super::model::{Kind, Report, Run, Segment, Task, Totals, local_label, role_name};
use crate::{t, tf};

/// The idle label the session-log parser gives a leader that waits on its subtasks.
const WAITING_FOR_SUBTASKS: &str = "waiting for subtasks";

/// Kinds that count as working time, in legend order.
pub const ACTIVE: [Kind; 5] = [
    Kind::Llm,
    Kind::Tool,
    Kind::Subagent,
    Kind::WaitPerson,
    Kind::Captain,
];

/// Milliseconds the agents spent working (everything but idle).
#[must_use]
pub fn active_ms(t: &Totals) -> u64 {
    t.agent_ms().saturating_sub(t.idle_ms)
}

/// `[(kind, ms)]` in legend order for kinds that took time; idle only when asked for.
#[must_use]
pub fn split(t: &Totals, with_idle: bool) -> Vec<(Kind, u64)> {
    Kind::ALL
        .into_iter()
        .zip(t.by_kind())
        .filter(|(k, ms)| *ms > 0 && (with_idle || *k != Kind::Idle))
        .collect()
}

/// Idle time spent by leaders waiting for subtasks, across the report.
#[must_use]
pub fn waiting_for_subtasks_ms(r: &Report) -> u64 {
    r.runs
        .iter()
        .flat_map(|x| &x.segments)
        .filter(|s| s.kind == "idle" && s.label == WAITING_FOR_SUBTASKS)
        .map(|s| s.ms)
        .sum()
}

#[must_use]
pub fn live(r: &Report) -> bool {
    r.runs.iter().any(|x| x.ended_at.is_none())
}

fn kind_phrase(k: Kind) -> &'static str {
    match k {
        Kind::Llm => t!("模型在想", "the model thinking"),
        Kind::Tool => t!("在跑命令", "running commands"),
        Kind::Subagent => t!("子 agent 在干活", "subagents working"),
        Kind::WaitPerson => t!("在等你回答", "waiting for you"),
        Kind::Captain => t!("Captain 在处理", "Captain handling it"),
        Kind::Idle => t!("空闲", "idle"),
    }
}

/// One sentence that answers "what happened": how long, how much, and what the working time
/// went on. Empty when no run has done anything yet. It never says "finished": a stopped task has a
/// report too.
#[must_use]
pub fn takeaway(r: &Report) -> String {
    let Some(root) = r.root() else {
        return String::new();
    };
    let t = &root.subtree;
    let work = active_ms(t);
    if work == 0 {
        return String::new();
    }
    let cost = money(super::costs::total(r), t.cost_is_estimate);
    let mut out = if live(r) {
        tf!(
            "已经跑了 {}，花了 {cost}。",
            "Running for {} so far, {cost} spent. ",
            dur(t.wall_ms)
        )
    } else {
        tf!(
            "用了 {}，花了 {cost}。",
            "Took {}, cost {cost}. ",
            dur(t.wall_ms)
        )
    };
    let mut top = split(t, false);
    top.sort_by_key(|a| std::cmp::Reverse(a.1));
    let parts: Vec<String> = top
        .iter()
        .take(2)
        .filter(|(_, ms)| pct(*ms, work) >= 10)
        .map(|(k, ms)| tf!("{}% 是{}", "{}% {}", pct(*ms, work), kind_phrase(*k)))
        .collect();
    if !parts.is_empty() {
        out.push_str(&tf!(
            "干活的 {} 里，{}。",
            "Of {} working time, {}. ",
            dur(work),
            parts.join(t!("，", ", "))
        ));
    }
    if t.idle_ms > work && waiting_for_subtasks_ms(r) * 2 >= t.idle_ms {
        out.push_str(t!(
            "负责人多数时间在等子任务，这是正常的等待。",
            "The leader spent most of its time waiting for subtasks, which is normal."
        ));
    }
    out.trim_end().to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Figure {
    pub label: String,
    pub value: String,
    pub sub: String,
}

/// 总时长 · 干活时间 · 花费 · Tokens.
#[must_use]
pub fn figures(r: &Report) -> Vec<Figure> {
    let Some(root) = r.root() else {
        return Vec::new();
    };
    let t = &root.subtree;
    let idle = if t.idle_ms == 0 {
        t!("没有空闲", "No idle time").to_owned()
    } else if waiting_for_subtasks_ms(r) * 2 >= t.idle_ms {
        tf!(
            "各 agent 另有空闲共 {}（多是等子任务）",
            "Plus {} idle, all agents added up (mostly waiting for subtasks)",
            dur(t.idle_ms)
        )
    } else {
        tf!(
            "各 agent 另有空闲共 {}",
            "Plus {} idle, all agents added up",
            dur(t.idle_ms)
        )
    };
    let tk = tokens(&t.tokens);
    vec![
        Figure {
            label: t!("总时长", "Total time").into(),
            value: dur(t.wall_ms),
            sub: if live(r) {
                t!("还在跑", "Still running").into()
            } else {
                tf!("{} 个运行", "{} runs", t.runs)
            },
        },
        Figure {
            label: t!("干活时间", "Working time").into(),
            value: dur(active_ms(t)),
            sub: idle,
        },
        Figure {
            label: t!("花费", "Cost").into(),
            // With the plan checks, as the task page counts it: the two showed different sums.
            value: money(super::costs::total(r), t.cost_is_estimate),
            sub: if t.cost_is_estimate {
                t!("按 token 估算", "Estimated from tokens").into()
            } else {
                t!("实际花费", "Actual cost").into()
            },
        },
        Figure {
            label: "Tokens".into(),
            value: if tk.is_empty() { "—".into() } else { tk },
            sub: t!("读进 → 写出", "Read → written").into(),
        },
    ]
}

/// Which rows the person unfolded. The root task starts open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open {
    pub keys: HashSet<String>,
    /// Rows folded by hand, so a default-open row stays shut once closed.
    pub shut: HashSet<String>,
}

impl Open {
    #[must_use]
    pub fn is_open(&self, key: &str, by_default: bool) -> bool {
        self.keys.contains(key) || (by_default && !self.shut.contains(key))
    }

    pub fn toggle(&mut self, key: &str, by_default: bool) {
        if self.is_open(key, by_default) {
            self.keys.remove(key);
            self.shut.insert(key.to_owned());
        } else {
            self.shut.remove(key);
            self.keys.insert(key.to_owned());
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `t:<task id>` or `r:<run id>`: what [`Open`] keys by.
    pub key: String,
    pub depth: usize,
    pub run: bool,
    pub title: String,
    /// `2 个运行` for a task, `haiku` for a run.
    pub caption: String,
    /// Working time by kind, idle left out.
    pub split: Vec<(Kind, u64)>,
    pub active_ms: u64,
    /// This row's share of the longest row's working time, for the bar's length.
    pub active_frac: f64,
    pub cost: String,
    /// Share of the whole report's cost.
    pub cost_frac: f64,
    pub tokens: String,
    pub tool_calls: u64,
    pub failed: u64,
    pub expandable: bool,
    pub open: bool,
}

fn failures<'a>(runs: impl Iterator<Item = &'a Run>) -> u64 {
    runs.flat_map(|x| &x.segments)
        .filter(|s| s.ok == Some(false))
        .count() as u64
}

fn children(r: &Report) -> HashMap<&str, Vec<&Task>> {
    let mut out: HashMap<&str, Vec<&Task>> = HashMap::new();
    for t in &r.tasks {
        if let Some(p) = t.parent_id.as_deref() {
            out.entry(p).or_default().push(t);
        }
    }
    out
}

/// The runs of `task` and every task under it.
fn subtree_runs<'a>(r: &'a Report, task: &str, kids: &HashMap<&str, Vec<&Task>>) -> Vec<&'a Run> {
    let mut ids = vec![task];
    let mut i = 0;
    while let Some(id) = ids.get(i).copied() {
        ids.extend(kids.get(id).into_iter().flatten().map(|t| t.id.as_str()));
        i += 1;
    }
    r.runs
        .iter()
        .filter(|x| x.task_id.as_deref().is_some_and(|t| ids.contains(&t)))
        .collect()
}

fn own_runs<'a>(r: &'a Report, task: &str) -> Vec<&'a Run> {
    let mut out: Vec<&Run> = r
        .runs
        .iter()
        .filter(|x| x.task_id.as_deref() == Some(task))
        .collect();
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    out
}

fn run_model(x: &Run) -> &str {
    if x.model.is_empty() {
        x.segments
            .iter()
            .find_map(|s| s.model.as_deref())
            .unwrap_or("")
    } else {
        &x.model
    }
}

/// A run that read tokens but never reported a cost (Luke 12/21: a verifier row read 63k tokens
/// and showed $0) says it doesn't know rather than claiming it was free.
fn cost_cell(t: &Totals) -> String {
    if t.cost_usd <= 0.0 && t.cost_is_estimate && t.tokens.read() > 0 {
        t!("未上报", "not reported").to_owned()
    } else {
        money(t.cost_usd, false)
    }
}

/// The table's rows: tasks depth first from the root, each open task's own runs before its
/// subtasks. A task row shows its subtree's figures, so it always sums what is under it.
#[must_use]
pub fn rows(r: &Report, open: &Open) -> Vec<Row> {
    let Some(root) = r.root() else {
        return Vec::new();
    };
    let kids = children(r);
    let whole = super::costs::total(r);
    let checks = r.planning.as_ref().filter(|p| p.cost_usd > 0.0);
    let mut out = Vec::new();
    let mut stack = vec![(root, 0usize)];
    while let Some((task, depth)) = stack.pop() {
        let sub = kids.get(task.id.as_str()).cloned().unwrap_or_default();
        let mine = own_runs(r, &task.id);
        let mut totals = task.subtree.clone();
        // The checks of the tree's plan belong to its root: without them the table's sum was less
        // than every other cost of the task (Mac mini 12/22).
        let checks = checks.filter(|_| depth == 0);
        totals.cost_usd += checks.map_or(0.0, |p| p.cost_usd);
        let key = format!("t:{}", task.id);
        let is_open = open.is_open(&key, depth == 0);
        let runs_in = subtree_runs(r, &task.id, &kids);
        out.push(row(
            key,
            depth,
            false,
            task.title.clone(),
            tf!("{} 个运行", "{} runs", runs_in.len()),
            &totals,
            whole,
            failures(runs_in.into_iter()),
            !mine.is_empty() || !sub.is_empty(),
            is_open,
        ));
        if !is_open {
            continue;
        }
        if let Some(p) = checks {
            out.push(row(
                "r:plan-checks".into(),
                depth + 1,
                true,
                t!("计划检查", "Plan checks").to_owned(),
                String::new(),
                p,
                whole,
                0,
                false,
                false,
            ));
        }
        for x in mine {
            let key = format!("r:{}", x.run_id);
            let open_run = open.is_open(&key, false);
            out.push(row(
                key,
                depth + 1,
                true,
                role_name(&x.role).to_owned(),
                run_model(x).to_owned(),
                &x.totals,
                whole,
                failures(std::iter::once(x)),
                !x.segments.is_empty(),
                open_run,
            ));
        }
        // Pushed in reverse so the first subtask is drawn first.
        for k in sub.into_iter().rev() {
            stack.push((k, depth + 1));
        }
    }
    let longest = out.iter().map(|x| x.active_ms).max().unwrap_or(0).max(1);
    for x in &mut out {
        #[allow(clippy::cast_precision_loss)]
        let f = x.active_ms as f64 / longest as f64;
        x.active_frac = f;
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn row(
    key: String,
    depth: usize,
    run: bool,
    title: String,
    caption: String,
    t: &Totals,
    whole: f64,
    failed: u64,
    expandable: bool,
    open: bool,
) -> Row {
    Row {
        key,
        depth,
        run,
        title,
        caption,
        split: split(t, false),
        active_ms: active_ms(t),
        active_frac: 0.0,
        cost: cost_cell(t),
        cost_frac: if whole > 0.0 {
            (t.cost_usd / whole).clamp(0.0, 1.0)
        } else {
            0.0
        },
        tokens: tokens(&t.tokens),
        tool_calls: t.tool_calls,
        failed,
        expandable,
        open,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub kind: Option<Kind>,
    pub label: String,
    pub ms: u64,
    pub cost: String,
    pub failed: bool,
    /// A command or tool call: shown in the code font.
    pub code: bool,
}

/// The run's `n` longest working stretches, longest first; idle and waits are not steps.
#[must_use]
pub fn slowest(x: &Run, n: usize) -> Vec<Step> {
    let mut steps: Vec<&Segment> = x
        .segments
        .iter()
        .filter(|s| !matches!(s.kind.as_str(), "idle" | "wait_person"))
        .collect();
    steps.sort_by_key(|a| std::cmp::Reverse(a.ms));
    steps.into_iter().take(n).map(step).collect()
}

fn step(s: &Segment) -> Step {
    let kind = Kind::parse(&s.kind);
    let mut label = local_label(&s.label);
    if let Some(tool) = &s.tool
        && !label.starts_with(tool.as_str())
    {
        label = format!("{tool}  {label}");
    }
    Step {
        kind,
        label,
        ms: s.ms,
        cost: s.cost_usd.map_or_else(|| "—".into(), |c| money(c, false)),
        failed: s.ok == Some(false),
        code: kind == Some(Kind::Tool),
    }
}

/// `最久的 5 步 · 共 41 步`.
#[must_use]
pub fn steps_caption(x: &Run, shown: usize) -> String {
    let all = x
        .segments
        .iter()
        .filter(|s| !matches!(s.kind.as_str(), "idle" | "wait_person"))
        .map(|s| s.merged.unwrap_or(1))
        .sum::<u64>();
    tf!(
        "最久的 {shown} 步 · 共 {} 步",
        "Longest {shown} steps · {} in all",
        count(all)
    )
}
