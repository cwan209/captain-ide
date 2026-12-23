//! The parts of the report around the timeline: where the time went by kind, the headline
//! figures, a stretch's detail on hover, and the hints.

use super::costs::unused_total;
use super::fmt::{dur, money, pct, small_money, tokens};
use super::model::{Kind, Report, Segment, Totals, local_label};
use crate::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Share {
    pub kind: Kind,
    pub ms: u64,
    pub pct: u64,
}

/// The kinds that took any time, in legend order, with their share of the agents' time.
#[must_use]
pub fn shares(t: &Totals) -> Vec<Share> {
    let whole = t.agent_ms();
    Kind::ALL
        .into_iter()
        .zip(t.by_kind())
        .filter(|(_, ms)| *ms > 0)
        .map(|(kind, ms)| Share {
            kind,
            ms,
            pct: pct(ms, whole),
        })
        .collect()
}

/// The headline: `总时长 14m05s · agent 22m · 7 个运行 · 1.2M→35k tokens · ~$0.84`.
#[must_use]
pub fn headline(t: &Totals) -> Vec<String> {
    let mut out = vec![
        tf!("总时长 {}", "total time {}", dur(t.wall_ms)),
        format!("agent {}", dur(t.agent_ms())),
        tf!("{} 个运行", "{} runs", t.runs),
    ];
    let tk = tokens(&t.tokens);
    if !tk.is_empty() {
        out.push(format!("{tk} tokens"));
    }
    out.push(money(t.cost_usd, t.cost_is_estimate));
    out
}

/// What a stretch was, line by line, for its hover card.
#[must_use]
pub fn detail(s: &Segment) -> Vec<String> {
    let kind = Kind::parse(&s.kind);
    let name = kind.map_or_else(|| s.kind.clone(), |k| format!("{} {}", k.icon(), k.name()));
    let merged = s.merged.map_or_else(String::new, |n| {
        tf!(" · 并了 {n} 段", " · merged {n} spans")
    });
    let mut out = vec![format!("{name} · {}{merged}", dur(s.ms))];
    let mut label = local_label(&s.label);
    if let Some(tool) = &s.tool
        && !label.starts_with(tool.as_str())
    {
        label = format!("{tool} {label}");
    }
    if !label.is_empty() {
        out.push(label);
    }
    if s.ok == Some(false) {
        out.push(t!("✗ 这一步失败了", "✗ This step failed").into());
    }
    let mut facts = Vec::new();
    if let Some(m) = &s.model {
        facts.push(m.clone());
    }
    if let Some(t) = &s.tokens {
        let tk = tokens(t);
        if !tk.is_empty() {
            facts.push(format!("{tk} tokens"));
        }
    }
    if let Some(c) = s.cost_usd {
        // A stretch's cost is the run's cost shared by tokens: always an estimate.
        facts.push(money(c, true));
    }
    if !facts.is_empty() {
        out.push(facts.join(" · "));
    }
    out
}

/// Where a hint's button leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Go {
    /// The run with the step it is about.
    Run(String),
    /// The cost detail under the 花费 view.
    Costs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HintRow {
    /// 可以更快, 可以更省, or 留意 when nothing says what it would save.
    pub lead: &'static str,
    /// `warn` hints get the caution look; the rest read as notes.
    pub warn: bool,
    pub text: String,
    /// `约可省 3m05s / $0.40`.
    pub saving: Option<String>,
    pub go: Option<Go>,
}

/// How much of a title the daemon's messages keep (`report/hints.rs`, `short`).
const NAMED: usize = 60;

/// Context carried for nothing is worth a line from this share of the cost on.
const WASTE: f64 = 0.05;

/// The run a hint is about: the one it names, else the task's longest-working one.
fn run_of(r: &Report, run: Option<&str>, task: Option<&str>) -> Option<Go> {
    let known = |id: &&str| r.runs.iter().any(|x| x.run_id == *id);
    if let Some(id) = run.filter(known) {
        return Some(Go::Run(id.to_owned()));
    }
    let task = task?;
    r.runs
        .iter()
        .filter(|x| x.task_id.as_deref() == Some(task))
        .max_by_key(|x| super::ledger::active_ms(&x.totals))
        .map(|x| Go::Run(x.run_id.clone()))
}

#[must_use]
pub fn hints(r: &Report) -> Vec<HintRow> {
    let root = r.root().map(|t| t.id.as_str());
    let mut out: Vec<HintRow> = r
        .hints
        .iter()
        .map(|h| {
            let task = h
                .task_id
                .as_deref()
                .filter(|id| Some(*id) != root)
                .and_then(|id| r.task(id))
                // A message that names the task itself would say it twice (Mac mini 12/22).
                .filter(|t| {
                    let start: String = t.title.chars().take(NAMED).collect();
                    start.is_empty() || !h.message.contains(&start)
                })
                .map(|t| tf!("［{}］", "[{}] ", t.title))
                .unwrap_or_default();
            let ms = h.saving_ms.filter(|m| *m > 0);
            let usd = h.saving_usd.filter(|u| *u > 0.0);
            let saving: Vec<String> = ms
                .map(dur)
                .into_iter()
                .chain(usd.map(|u| money(u, false)))
                .collect();
            HintRow {
                lead: match (ms, usd) {
                    (Some(_), _) => t!("可以更快：", "Could be faster: "),
                    (None, Some(_)) => t!("可以更省：", "Could cost less: "),
                    (None, None) => t!("留意：", "Worth knowing: "),
                },
                warn: h.severity == "warn",
                text: format!("{task}{}", h.message),
                saving: (!saving.is_empty())
                    .then(|| tf!("约可省 {}", "could save about {}", saving.join(" / "))),
                go: run_of(r, h.run_id.as_deref(), h.task_id.as_deref()),
            }
        })
        .collect();
    if let Some((usd, share)) = unused_total(r).filter(|(_, share)| *share >= WASTE) {
        out.push(HintRow {
            lead: t!("可以更省：", "Could cost less: "),
            warn: true,
            text: tf!(
                "启动时带上、后来没用到的内容花了 {}，占 {}。",
                "What was loaded at the start and never used cost {}, {} of the total.",
                small_money(usd),
                super::costs::pct(share)
            ),
            saving: None,
            go: Some(Go::Costs),
        });
    }
    out.sort_by_key(|h| !h.warn);
    out
}
