//! The line over the report's list: what the bar under the pointer is, or how to read the view.

use super::fmt::{began, clock, dur, money, small_money, tokens};
use super::ledger::kind_phrase;
use super::list::{Bar, Item, List, View, What};
use super::model::{Report, Segment, local_label};
use crate::{t, tf};

fn stretch(s: &Segment, b: &Bar) -> String {
    let What::Stretch(kind, _) = b.what else {
        return String::new();
    };
    let mut label = local_label(&s.label);
    if let Some(tool) = &s.tool
        && !label.starts_with(tool.as_str())
    {
        label = format!("{tool} {label}");
    }
    // The label goes last but one: a long one is cut off with all that follows it.
    let mut out = format!("{}  {} {}", began(&s.start), kind_phrase(kind), dur(s.ms));
    if b.failed {
        out.push_str(t!("，失败了", ", failed"));
    }
    if !label.trim().is_empty() {
        out.push_str(&tf!("：{}", ": {}", label.trim()));
    }
    let mut facts = Vec::new();
    if let Some(n) = s.merged {
        facts.push(tf!("并了 {n} 段", "{n} stretches merged"));
    }
    if let Some(tk) = s.tokens.as_ref().map(tokens).filter(|x| !x.is_empty()) {
        facts.push(format!("{tk} tokens"));
    }
    if let Some(c) = s.cost_usd {
        // A stretch's cost is the run's cost shared by tokens: always an estimate.
        facts.push(money(c, true));
    }
    facts.insert(0, out);
    facts.join(" · ")
}

/// What the bar under the pointer is, on one line.
#[must_use]
pub fn tip(r: &Report, item: &Item, bar: &Bar) -> String {
    let run = item.run.and_then(|i| r.runs.get(i));
    match bar.what {
        What::Life => run.map_or_else(String::new, |x| {
            let from = began(&x.created_at);
            match x.ended_at.as_deref() {
                Some(end) => tf!(
                    "{from} 到 {}：这个 agent 从开始到结束",
                    "{from} to {}: this agent from start to end",
                    began(end)
                ),
                None => tf!("{from} 开始，还在跑", "Started {from}, still running"),
            }
        }),
        What::Stretch(_, i) => run
            .and_then(|x| x.segments.get(i))
            .map_or_else(String::new, |s| stretch(s, bar)),
        What::Sum(kind, ms) => format!("{} · {}", kind_phrase(Some(kind)), dur(ms)),
        What::Money(part, usd) => format!("{} · {}", part.name(), small_money(usd)),
    }
}

/// The line while nothing is pointed at: how to read this view.
#[must_use]
pub fn how_to_read(l: &List, view: View) -> String {
    match view {
        View::Line => tf!(
            "{} 到 {}，指着一段看它在干什么",
            "{} to {}; point at a stretch to see what it was",
            clock(l.from_ms),
            clock(l.to_ms)
        ),
        View::Time => t!(
            "最长的排满一行，点一行看最久的几步",
            "The longest fills its row; click a row for its longest steps"
        )
        .into(),
        View::Cost => t!(
            "一条就是一个 agent 花的钱",
            "Each bar is what one agent cost"
        )
        .into(),
    }
}
