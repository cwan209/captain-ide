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
use crate::sql::query_one;
use crate::{Core, Result};

fn line(d: &PlanDecision) -> String {
    let choice = one_line(&d.choice);
    match opt_line(d.question.as_ref()) {
        Some(q) => format!("- {q} → {choice}"),
        None => format!("- {choice}"),
    }
}

fn lines(parts: Option<&PlanParts>) -> Vec<String> {
    parts.map_or_else(Vec::new, |p| p.decisions.iter().map(line).collect())
}

/// The plan of `id` as the person last had it: as it was approved, or as they or Quoll, who speaks
/// for them, wrote it since. `None` when that has no parts, or only its leader ever wrote one.
fn as_approved(conn: &Connection, id: &str) -> Result<Option<PlanParts>> {
    let parts = query_one(
        conn,
        "SELECT json_extract(payload, '$.parts') FROM events
         WHERE entity = 'task' AND entity_id = ?1 AND type = 'plan.prose_set'
           AND (actor IN ('user', 'captain') OR seq < (
             SELECT max(seq) FROM events
             WHERE entity = 'task' AND entity_id = ?1 AND type = 'task.updated'
               AND json_extract(payload, '$.before.phase') = 'draft'
               AND json_extract(payload, '$.after.phase') = 'approved'))
         ORDER BY seq DESC LIMIT 1",
        &[&id],
        |r| r.get::<_, Option<String>>(0).or_internal(),
    )?;
    parts
        .flatten()
        .map(|p| serde_json::from_str(&p).or_internal())
        .transpose()
}

/// The section of a task's brief, or nothing.
pub(crate) fn section(lines: &[String], since: &[String]) -> Option<String> {
    let since = if since.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nAfter the approval the person wrote this in the chat, word for word. Where it says something else than a line above, it is the newer decision and holds instead, and a later one here holds before an earlier one: no need to ask them again.\n\n{}",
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
                let mut of_it = lines(as_approved(&self.conn, &id)?.as_ref());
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
