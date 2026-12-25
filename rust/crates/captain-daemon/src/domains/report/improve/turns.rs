//! A run's timeline cut into turns: one model reply and what it set going.

use std::collections::HashMap;

use captain_adapters::SessionCommand;
use captain_core::Run;

use super::super::build::Seg;
use super::super::model::{SegmentKind, Tokens, read_ratio};
use super::facts::Cost;
use crate::clock::ms_from_iso;

/// A reply no longer than this that called no tool says that there is nothing to do.
const FEW_TOKENS: u64 = 200;

#[derive(Debug)]
pub struct Turn {
    pub cost: Cost,
    pub commands: Vec<String>,
    pub used_tools: bool,
    /// Woken by a message, it used no tool and said a line.
    pub idle: bool,
    pub label: String,
}

/// `run.cost_usd` shared out by what each reply weighs in tokens, as in the report.
#[must_use]
pub fn turns(run: &Run, segs: &[Seg], commands: &[SessionCommand]) -> Vec<Turn> {
    let read = read_ratio(&run.model);
    let mut all = Tokens::default();
    for t in segs.iter().filter_map(|s| s.tokens.as_ref()) {
        all.add(t);
    }
    let per_weight = match run.cost_usd {
        Some(usd) if all.weight(read) > 0.0 => usd / all.weight(read),
        _ => 0.0,
    };
    let mut by_start: HashMap<i64, Vec<&str>> = HashMap::new();
    for c in commands {
        let at = ms_from_iso(&c.start).unwrap_or_default();
        by_start.entry(at).or_default().push(&c.command);
    }
    let mut out: Vec<Turn> = Vec::new();
    let mut waited = false;
    let mut until = 0;
    for s in segs {
        match s.kind {
            SegmentKind::Llm => {
                // Only after a reply that called nothing was the session at rest.
                let woken = waited && out.last().is_some_and(|t| !t.used_tools);
                let output = s.tokens.map_or(0, |t| t.output);
                out.push(Turn {
                    cost: Cost {
                        calls: 0,
                        ms: s.ms(),
                        usd: s.tokens.map_or(0.0, |t| t.weight(read)) * per_weight,
                    },
                    commands: Vec::new(),
                    used_tools: false,
                    idle: woken && output > 0 && output <= FEW_TOKENS && s.ok != Some(false),
                    label: s.label.clone(),
                });
                waited = false;
                until = s.end;
            }
            SegmentKind::Tool | SegmentKind::Subagent => {
                if let Some(turn) = out.last_mut() {
                    turn.idle = false;
                    turn.used_tools = true;
                    // Calls of one reply overlap: only what each adds counts.
                    let added = s.end.saturating_sub(s.start.max(until));
                    turn.cost.ms += u64::try_from(added).unwrap_or(0);
                    until = until.max(s.end);
                    let ran = by_start.remove(&s.start).unwrap_or_default();
                    turn.commands.extend(ran.into_iter().map(str::to_owned));
                }
            }
            _ => waited = true,
        }
    }
    out
}
