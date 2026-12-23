//! What the report says around its list: what could be faster or cheaper.

use super::costs::unused_total;
use super::fmt::{dur, money, small_money};
use super::model::Report;
use crate::{t, tf};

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
