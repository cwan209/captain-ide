//! What finished work took, beside what was expected of it (Luke 12/26). A plan's sizes are guesses
//! made before the work, and nobody held them against what came of it, so the next plan guessed the
//! same way. A tree's leader gets the tasks finished in the same repository with its brief, and each
//! subtask's own numbers when that one is done.

mod measured;

use std::collections::HashMap;
use std::path::PathBuf;

use captain_core::domains::runs::RunListParams;
use captain_core::{Core, Event, RunRole, RunState, Size, Task, TaskIntent, TaskNode};
use captain_protocol::CaptainError;

pub use measured::Measured;

use super::leader_guide::leader_brief;
use crate::clock::ms_from_iso;
use crate::domains::lessons::giving::repo_of;
use crate::domains::runs::service::IN_BACKGROUND;
use crate::domains::tasks::decided::events;
use crate::runtime::Runtime;
use crate::store::Store;

const MINUTE: i64 = 60_000;
/// Finished tasks a leader is shown.
const SHOWN: usize = 12;
/// With fewer than these from its own repository it is shown those of others too.
const ENOUGH: usize = 3;
/// Finished tasks looked at for one brief: each costs a read of its runs' events.
const LOOKED_AT: usize = 40;

/// An agent at work gives a sign whenever it turns from reading to writing or to running commands.
/// One without any for this long was not at work: the computer
/// slept, or was off.
const SILENT: i64 = 60 * MINUTE;

/// The working minutes a size stands for, at most. The guide names the same numbers.
#[must_use]
pub const fn at_most(size: Size) -> i64 {
    match size {
        Size::S => 5,
        Size::M => 20,
        Size::L => 40,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Took {
    pub minutes: i64,
    /// Changed lines as [`Measured`] wrote them down.
    pub diff: Option<String>,
    pub size: Option<Size>,
}

impl Took {
    /// "31 min of work, +1800 −20 lines in 14 files; estimated M (up to 20 min)".
    #[must_use]
    pub fn said(&self) -> String {
        let mut out = format!("{} min of work", self.minutes);
        if let Some(d) = &self.diff {
            out.push_str(", ");
            out.push_str(d);
        }
        if let Some(s) = self.size {
            out = format!("{out}; estimated {} (up to {} min)", s.as_str(), at_most(s));
        }
        out
    }

    /// Longer than the estimate, `times` over.
    #[must_use]
    pub fn beyond(&self, times: i64) -> bool {
        self.size.is_some_and(|s| self.minutes > times * at_most(s))
    }
}

/// A field of what an event changed, before or after it.
fn field<'a>(e: &'a Event, side: &str, name: &str) -> Option<&'a str> {
    e.payload.get(side)?.get(name)?.as_str()
}

/// When the task was handed over to its check.
fn handed_over(c: &Core, task: &str) -> Result<Vec<i64>, CaptainError> {
    let intent = |e: &Event, side: &str| field(e, side, "intent") == Some("verify");
    Ok(events(c, "task", task, 10_000)?
        .iter()
        .filter(|e| intent(e, "after") && !intent(e, "before"))
        .filter_map(|e| ms_from_iso(&e.ts))
        .collect())
}

/// How long a run's agent was at work: not what it waited for a person, a limit or its check. Its
/// own commands count that ran on in the background until it took them up again: a build of 20
/// minutes was told as one (real Claude, 12/26). A night that the computer slept through or was off
/// does not (round 152, 12/26).
fn worked_ms(c: &Core, run: &str, over: &[i64], now_ms: i64) -> Result<i64, CaptainError> {
    let mut total: i64 = 0;
    let mut since: Option<i64> = None;
    // Its last sign while at work.
    let mut sign: Option<i64> = None;
    let step = |sign: Option<i64>, at: i64| {
        let past = sign.map(|s| at - s);
        past.filter(|d| (0..SILENT).contains(d)).unwrap_or(0)
    };
    // When it began the turn that left a command running, and when that turn ended.
    let mut left: Option<(i64, i64)> = None;
    for e in events(c, "run", run, 10_000)? {
        let at = ms_from_iso(&e.ts).unwrap_or(now_ms);
        let state = field(&e, "after", "state");
        // Written by the next daemon, whenever that started.
        if state != Some(RunState::Interrupted.as_str()) {
            total += step(sign, at);
        }
        sign = sign.map(|_| at);
        let Some(state) = state else {
            continue;
        };
        let from = since.take();
        if state == RunState::Working.as_str() {
            if let Some((began, ended)) = left.take()
                && !over.iter().any(|t| (began..=at).contains(t))
            {
                total += (at - ended).max(0);
            }
            (since, sign) = (Some(at), Some(at));
            continue;
        }
        sign = None;
        let signal = field(&e, "after", "lastSignal");
        if let Some(from) = from {
            left = signal
                .is_some_and(|s| s.ends_with(IN_BACKGROUND))
                .then_some((from, at));
        } else if state != RunState::Idle.as_str() {
            left = None;
        }
    }
    Ok(total + step(sign, now_ms))
}

/// What the workers of a task took until now; `None` when none worked on it.
pub fn took(c: &Core, task: &Task, now_ms: i64) -> Result<Option<Took>, CaptainError> {
    let runs = c.run_list(&RunListParams {
        task_id: Some(task.id.clone()),
        limit: Some(50),
        ..RunListParams::default()
    })?;
    let over = handed_over(c, &task.id)?;
    let mut ms = 0;
    let mut diff = None;
    // Newest first.
    for r in runs
        .items
        .iter()
        .filter(|r| r.role == RunRole::Worker && r.trial_id.is_none())
    {
        ms += worked_ms(c, &r.id, &over, now_ms)?;
        diff = diff.or_else(|| r.diff_stat.clone());
    }
    Ok((ms > 0).then(|| Took {
        // Half a minute is one, not none.
        minutes: ((ms + MINUTE / 2) / MINUTE).max(1),
        diff,
        size: task.size,
    }))
}

/// The tasks a worker finished, newest first, each with the repository its tree works in.
fn finished(rt: &Runtime, nodes: &HashMap<String, TaskNode>) -> Vec<(Task, Option<PathBuf>)> {
    let mut leaves: Vec<&TaskNode> = nodes
        .values()
        .filter(|n| n.task.intent == TaskIntent::Done && n.child_count == 0 && !n.task.is_option)
        .collect();
    leaves.sort_by(|a, b| b.task.updated_at.cmp(&a.task.updated_at));
    leaves
        .into_iter()
        .map(|n| (n.task.clone(), repo_in(rt, nodes, &n.task.id)))
        .collect()
}

fn repo_in(rt: &Runtime, nodes: &HashMap<String, TaskNode>, id: &str) -> Option<PathBuf> {
    let mut n = nodes.get(id)?;
    // Deeper than any real tree: bad data must not hang a start.
    for _ in 0..64 {
        match n.task.parent_id.as_ref().and_then(|p| nodes.get(p)) {
            Some(up) => n = up,
            None => break,
        }
    }
    (!n.task.no_repo).then(|| repo_of(rt, &n.task))
}

fn section(rt: &Runtime, c: &Core, root: &str) -> Result<Option<String>, CaptainError> {
    let nodes = c.task_nodes()?;
    let here = repo_in(rt, &nodes, root);
    let (own, others): (Vec<_>, Vec<_>) = finished(rt, &nodes)
        .into_iter()
        .partition(|(_, repo)| *repo == here);
    let now = rt.clock.now_ms();
    let look = |tasks: Vec<(Task, Option<PathBuf>)>| -> Result<Vec<(String, Took)>, CaptainError> {
        let mut out = Vec::new();
        for (t, _) in tasks.into_iter().take(LOOKED_AT) {
            if out.len() == SHOWN {
                break;
            }
            if let Some(took) = took(c, &t, now)? {
                out.push((t.title, took));
            }
        }
        Ok(out)
    };
    let mut list = look(own)?;
    let mut whose = "in this repository";
    if list.len() < ENOUGH {
        list.extend(look(others)?);
        list.truncate(SHOWN);
        whose = "here and in other repositories";
    }
    if list.is_empty() {
        return Ok(None);
    }
    let lines: Vec<String> = list
        .iter()
        .map(|(title, t)| format!("- \"{title}\": {}", t.said()))
        .collect();
    let sized = list.iter().filter(|(_, t)| t.size.is_some()).count();
    let over = list.iter().filter(|(_, t)| t.beyond(1)).count();
    let held = if sized == 0 {
        String::new()
    } else {
        format!(" Of the {sized} with an estimate, {over} took longer than it.")
    };
    Ok(Some(format!(
        "## What finished tasks took\n\nThe last ones {whose}, newest first: the time their workers were at work, without waiting.{held} Size new work by these, not by feeling: find the one most like it.\n\n{}",
        lines.join("\n")
    )))
}

/// [`leader_brief`] with what finished tasks took.
#[must_use]
pub fn sized_brief(rt: &Runtime, store: &Store, brief: &str, root: &str, planning: bool) -> String {
    let mut out = leader_brief(brief, root, planning);
    match store.query(|c| section(rt, c, root)) {
        Ok(Some(s)) => {
            out.push_str("\n\n");
            out.push_str(&s);
        }
        Ok(None) => {}
        // A leader without the numbers is as good as one before 12/26.
        Err(err) => tracing::warn!(task = root, error = %err, "could not read what tasks took"),
    }
    out
}

#[cfg(test)]
#[path = "took_tests.rs"]
pub(super) mod tests;
