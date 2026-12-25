//! What the person approved with a plan holds for every task under it. A subtask's brief went
//! against a decision of the approved plan, its worker built the brief, and its verifier passed it:
//! neither had ever seen the decision, and the person found out by asking (real Claude, 12/24).
//!
//! A leader may write its plan again after the approval. What it changes there is not what the
//! person approved, and did stand in the briefs as such (exploratory TQ100, 12/24).

use std::collections::HashSet;

use rusqlite::Connection;

use super::find_plan;
use super::parts::{PlanDecision, PlanParts, one_line, opt_line};
use crate::error::OrInternal;
use crate::model::TaskPhase;
use crate::sql::{query, query_one};
use crate::{Core, Result};

/// Between a decision's question and what was chosen.
const ANSWER: &str = " → ";

fn line(d: &PlanDecision) -> String {
    let choice = one_line(&d.choice);
    match opt_line(d.question.as_ref()) {
        Some(q) => format!("- {q}{ANSWER}{choice}"),
        None => format!("- {choice}"),
    }
}

fn lines(parts: Option<&PlanParts>) -> Vec<String> {
    parts.map_or_else(Vec::new, |p| p.decisions.iter().map(line).collect())
}

/// The event that approved the plan of `id` last before event `until`, else 0.
pub(super) fn approved_at(conn: &Connection, id: &str, until: i64) -> Result<i64> {
    let seq = query_one(
        conn,
        "SELECT max(seq) FROM events
         WHERE entity = 'task' AND entity_id = ?1 AND type = 'task.updated' AND seq < ?2
           AND json_extract(payload, '$.before.phase') = 'draft'
           AND json_extract(payload, '$.after.phase') = 'approved'",
        &[&id, &until],
        |r| r.get::<_, Option<i64>>(0).or_internal(),
    )?;
    Ok(seq.flatten().unwrap_or(0))
}

/// The decisions in the plan of `id` that the person stands behind, as they were before event
/// `until`: those it was approved with, or that they wrote since. Quoll speaks for them only in the
/// lines it changed: it writes the whole plan back, and with it what the leader had put there, which
/// then read as approved (exploratory TQ108, 12/25).
fn approved_lines(conn: &Connection, id: &str, until: i64) -> Result<Vec<String>> {
    let approved = approved_at(conn, id, until)?;
    let written = query(
        conn,
        "SELECT seq, actor, json_extract(payload, '$.parts') FROM events
         WHERE entity = 'task' AND entity_id = ?1 AND type = 'plan.prose_set' AND seq < ?2
         ORDER BY seq",
        &[&id, &until],
        |r| {
            Ok((
                r.get::<_, i64>(0).or_internal()?,
                r.get::<_, String>(1).or_internal()?,
                r.get::<_, Option<String>>(2).or_internal()?,
            ))
        },
    )?;
    let (mut before, mut agreed) = (Vec::new(), Vec::new());
    for (seq, actor, parts) in written {
        let parts = parts.map(|p| serde_json::from_str::<PlanParts>(&p).or_internal());
        let now = lines(parts.transpose()?.as_ref());
        if seq < approved || actor == "user" {
            agreed.clone_from(&now);
        } else if actor == "captain" {
            let (kept, gone): (Vec<_>, Vec<_>) = agreed.into_iter().partition(|l| now.contains(l));
            let mut next = now.clone();
            next.retain(|l| kept.contains(l) || !before.contains(l));
            // What the leader had taken out already was not in front of Quoll, unless Quoll answered
            // the same question anew.
            let answered = |l: &str| {
                let asked = |l: &str| l.split_once(ANSWER).map(|(q, _)| q.to_owned());
                asked(l).is_some_and(|q| next.iter().any(|n| asked(n).as_ref() == Some(&q)))
            };
            let lost: Vec<_> = gone
                .into_iter()
                .filter(|l| !before.contains(l) && !answered(l))
                .collect();
            next.extend(lost);
            agreed = next;
        }
        before = now;
    }
    Ok(agreed)
}

/// The section of a task's brief, or nothing. "Tell Ana when it is done", said to Quoll, reached the
/// leader too: Ana got two answers, and the check failed twice for one it could not see (real
/// Claude, 12/25).
pub(crate) fn section(lines: &[String], since: &[String]) -> Option<String> {
    let since = if since.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nAfter the approval the person wrote this, word for word. Where it says something else than a line above, it is the newer decision and holds instead, and a later one here holds before an earlier one: no need to ask them again. When they ask in it to tell or answer somebody on GitHub, that is for whom they said it to (in the chat: Quoll) and no part of this task: do not write there for it, and no check fails because of it.\n\n{}",
            since.join("\n")
        )
    };
    (!lines.is_empty()).then(|| {
        format!(
            "## Decided with the person\n\nThe person approved these with the plan, so they hold for this task too, before anything its brief says. When the brief goes against one, or you find that one cannot be kept, do not choose yourself and do not only note it somewhere: ask before you build it (`capi ask create`). It stands until the person says otherwise.\n\n{}{since}",
            lines.join("\n")
        )
    })
}

impl Core {
    /// The decisions that went and that came in the approved plan of `r` since event `seq`, or
    /// since its approval when that came later, as far as the person stands behind them.
    pub fn plan_redecided(&self, r: &str, seq: i64) -> Result<(Vec<String>, Vec<String>)> {
        let id = self.task_row(r)?.id;
        let seq = seq.max(approved_at(&self.conn, &id, i64::MAX)?);
        let old = approved_lines(&self.conn, &id, seq.saturating_add(1))?;
        let new = approved_lines(&self.conn, &id, i64::MAX)?;
        let only = |of: &[String], not: &[String]| {
            of.iter().filter(|l| !not.contains(l)).cloned().collect()
        };
        Ok((only(&old, &new), only(&new, &old)))
    }

    /// The decisions of the approved plans of the task and of those above it, from the top down,
    /// a line each.
    pub fn plan_decided(&self, r: &str) -> Result<Vec<String>> {
        let mut at = Some(self.task_row(r)?.id);
        let mut seen = HashSet::new();
        let mut plans = Vec::new();
        while let Some(id) = at.filter(|id| seen.insert(id.clone())) {
            let task = self.task_row(&id)?;
            if task.phase == TaskPhase::Approved
                && let Some(now) = find_plan(&self.conn, &id)?
            {
                let mut of_it = approved_lines(&self.conn, &id, i64::MAX)?;
                let now = lines(now.parts.as_ref());
                let since: Vec<_> = now
                    .iter()
                    .filter(|l| !of_it.contains(l))
                    .map(|l| l.trim_start_matches("- "))
                    .collect();
                if !since.is_empty() {
                    let since = since.join("; ");
                    of_it.push(format!("- (Its leader wrote this into the plan after the approval. It counts only where the person agreed to it, in an answer or a comment.) {since}"));
                }
                plans.push(of_it);
            }
            at = task.parent_id;
        }
        Ok(plans.into_iter().rev().flatten().collect())
    }
}
