//! What the report says in words and figures: the two lines on top, the four figures, where the
//! working time went, and a run's slowest steps. Idle time is left out of the shares by default:
//! most of it is a leader waiting for its subtasks, which is how a tree runs, not time to win back.

use std::collections::HashSet;

use super::fmt::{count, dur, epoch_ms, money, pct};
use super::model::{Kind, Report, Run, Segment, Totals, local_label};
use crate::{t, tf};

/// The idle label the session-log parser gives a leader that waits on its subtasks.
const WAITING_FOR_SUBTASKS: &str = "waiting for subtasks";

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

/// What a stretch was, in words a person says; `None` is a kind this build does not know.
#[must_use]
pub fn kind_phrase(k: Option<Kind>) -> &'static str {
    match k {
        Some(Kind::Llm) => t!("模型在想", "the model thinking"),
        Some(Kind::Tool) => t!("在跑命令", "running commands"),
        Some(Kind::Subagent) => t!("子 agent 在干活", "subagents working"),
        Some(Kind::WaitPerson) => t!("在等你回答", "waiting for you"),
        Some(Kind::Captain) => t!("Captain 在处理", "Captain handling it"),
        Some(Kind::Idle) => t!("空闲", "idle"),
        None => t!("其他", "other"),
    }
}

/// What the agents did themselves: working time without the waits for a person.
#[must_use]
pub fn worked_ms(t: &Totals) -> u64 {
    active_ms(t).saturating_sub(t.wait_person_ms)
}

/// What happened, in two lines: how long and how much, then what the working time went on. `None`
/// when no run has done anything yet. It never says "finished": a stopped task has a report too.
#[must_use]
pub fn takeaway(r: &Report) -> Option<(String, String)> {
    let t = &r.root()?.subtree;
    if active_ms(t) == 0 {
        return None;
    }
    let cost = money(super::costs::total(r), t.cost_is_estimate);
    let head = if live(r) {
        tf!(
            "已经跑了 {}，花了 {cost}",
            "Running for {} so far, {cost} spent",
            dur(t.wall_ms)
        )
    } else {
        tf!(
            "用了 {}，花了 {cost}",
            "Took {}, cost {cost}",
            dur(t.wall_ms)
        )
    };
    let work = worked_ms(t);
    let mut top = split(t, false);
    top.retain(|(k, ms)| *k != Kind::WaitPerson && pct(*ms, work) >= 10);
    top.sort_by_key(|a| std::cmp::Reverse(a.1));
    let parts: Vec<String> = top
        .iter()
        .take(2)
        .map(|(k, ms)| {
            let phrase = kind_phrase(Some(*k));
            // 「是 Captain 在处理」: a Latin word stands apart from the Chinese before it.
            let gap = if phrase.starts_with(|c: char| c.is_ascii()) {
                " "
            } else {
                ""
            };
            tf!("{}% 是{gap}{phrase}", "{}% {phrase}", pct(*ms, work))
        })
        .collect();
    let mut more = String::new();
    if !parts.is_empty() {
        more.push_str(&tf!(
            "干活的 {} 里，{}。",
            "Of {} working time, {}. ",
            dur(work),
            parts.join(t!("，", ", "))
        ));
    }
    if t.wait_person_ms > 0 {
        more.push_str(&tf!(
            "另有 {} 在等你。",
            "Another {} went on waiting for you. ",
            dur(t.wait_person_ms)
        ));
    }
    if t.idle_ms > work && waiting_for_subtasks_ms(r) * 2 >= t.idle_ms {
        more.push_str(t!(
            "负责人多数时间在等子任务，这是正常的等待。",
            "The leader spent most of its time waiting for subtasks, which is normal."
        ));
    }
    Some((head, more.trim_end().to_owned()))
}

/// 总时长 · 干活时间 · 等你回答 · 花费, as label and value.
#[must_use]
pub fn figures(r: &Report) -> Vec<(&'static str, String)> {
    let Some(root) = r.root() else {
        return Vec::new();
    };
    let t = &root.subtree;
    vec![
        (t!("总时长", "Total time"), dur(t.wall_ms)),
        (t!("干活时间", "Working time"), dur(worked_ms(t))),
        (
            t!("等你回答", "Waiting for you"),
            if t.wait_person_ms == 0 {
                t!("没有", "None").into()
            } else {
                dur(t.wait_person_ms)
            },
        ),
        // With the plan checks, as the task page counts it: the two showed different sums.
        (
            t!("花费", "Cost"),
            money(super::costs::total(r), t.cost_is_estimate),
        ),
    ]
}

/// What the person unfolded: a run's row by its id, the cost detail and its own rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Open(HashSet<String>);

impl Open {
    #[must_use]
    pub fn is_open(&self, key: &str) -> bool {
        self.0.contains(key)
    }

    pub fn toggle(&mut self, key: &str) {
        if !self.0.remove(key) {
            self.0.insert(key.to_owned());
        }
    }

    pub fn open(&mut self, key: &str) {
        self.0.insert(key.to_owned());
    }
}

#[must_use]
pub fn run_model(x: &Run) -> &str {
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
#[must_use]
pub fn cost_cell(t: &Totals) -> String {
    if t.cost_usd <= 0.0 && t.cost_is_estimate && t.tokens.read() > 0 {
        t!("未上报", "not reported").to_owned()
    } else {
        money(t.cost_usd, false)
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

/// The run's `n` longest working stretches, longest first; idle and waits are not steps, and a tool
/// that asked the person took only the time around the wait.
#[must_use]
pub fn slowest(x: &Run, n: usize) -> Vec<Step> {
    let waits = waits(x);
    let mut steps: Vec<(u64, &Segment)> = x
        .segments
        .iter()
        .filter(|s| !matches!(s.kind.as_str(), "idle" | "wait_person"))
        .map(|s| (s.ms.saturating_sub(waited_ms(s, &waits)), s))
        .collect();
    steps.sort_by_key(|(ms, _)| std::cmp::Reverse(*ms));
    let longest = steps.into_iter().take(n);
    longest.map(|(ms, s)| step(s, ms)).collect()
}

/// When the run waited for the person, each instant once.
fn waits(x: &Run) -> Vec<(i64, i64)> {
    let mut all: Vec<_> = x
        .segments
        .iter()
        .filter(|s| s.kind == "wait_person")
        .filter_map(|s| Some((epoch_ms(&s.start)?, epoch_ms(&s.end)?)))
        .collect();
    all.sort_unstable();
    let mut until = i64::MIN;
    for w in &mut all {
        w.0 = w.0.max(until);
        until = until.max(w.1);
    }
    all
}

/// How much of a step was such a wait.
fn waited_ms(s: &Segment, waits: &[(i64, i64)]) -> u64 {
    let (Some(a), Some(b)) = (epoch_ms(&s.start), epoch_ms(&s.end)) else {
        return 0;
    };
    waits
        .iter()
        .map(|w| u64::try_from(b.min(w.1) - a.max(w.0)).unwrap_or(0))
        .sum()
}

fn step(s: &Segment, ms: u64) -> Step {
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
        ms,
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
