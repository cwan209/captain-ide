//! A decision of an approved plan changes while agents work under it: the person changed their mind,
//! and Quoll corrected the plan, or they did on its page. Those agents had read the old one in their
//! briefs, as a rule that comes before anything else, and only a failed check told them of the new
//! one (exploratory TQ107, 12/25).

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Core, Run, RunRole, TaskIntent, TaskPhase, TaskTreeParams};
use captain_protocol::CaptainError;

use super::Tasks;
use super::reworded::Change;

fn said(gone: &[String], new: &[String]) -> String {
    let part = |head: &str, lines: &[String]| {
        if lines.is_empty() {
            String::new()
        } else {
            format!("\n\n{head}\n{}", lines.join("\n"))
        }
    };
    part("No longer:", gone) + &part("Now:", new)
}

impl Tasks {
    pub(super) async fn tell_redecided(&self, c: &Change) -> Result<(), CaptainError> {
        let Some(first) = c.seqs.iter().min().filter(|_| c.plan) else {
            return Ok(());
        };
        let before = i64::try_from(*first).unwrap_or(i64::MAX).saturating_sub(1);
        let (runs, gone, new) = self.store.query(|core| {
            let (gone, new) = core.plan_redecided(&c.task, before)?;
            let approved = core.task_get(&c.task)?.task.task.phase == TaskPhase::Approved;
            let runs = if approved && !(gone.is_empty() && new.is_empty()) {
                at_work_since_before(core, &c.task, &c.at)?
            } else {
                Vec::new()
            };
            Ok((runs, gone, new))
        })?;
        let said = said(&gone, &new);
        for run in runs {
            let then = if run.role == RunRole::Worker {
                "They hold for your task before anything its brief says, and your work is checked against them. Change what no longer fits and keep the rest; most of them may have nothing to do with your task."
            } else {
                "They hold for the whole tree. Compare its subtasks with them, finished ones too: change, add or cancel what no longer fits, and keep the rest. There may be a new subtask for it already."
            };
            let text = format!(
                "[capi] The person changed what the approved plan says while you were working.{said}\n\n{then}"
            );
            let sent = self.rt.run_control();
            if let Err(e) = sent.send_to_run(&run.id, &text, Origin::System).await {
                tracing::warn!(run_id = run.id, error = %e, "could not tell an agent of a decision");
            }
        }
        Ok(())
    }
}

/// The workers and leaders of the tree under `task` that are up since before `at`, on tasks that are
/// not finished: whoever starts later reads the new decisions.
fn at_work_since_before(core: &Core, task: &str, at: &str) -> Result<Vec<Run>, CaptainError> {
    let tree = core.task_tree(&TaskTreeParams {
        root_id: Some(task.to_owned()),
        depth: None,
        include_archived: None,
    })?;
    let mut found = Vec::new();
    for n in tree
        .nodes
        .iter()
        .filter(|n| n.task.intent == TaskIntent::Todo)
    {
        let runs = core.run_list(&RunListParams {
            task_id: Some(n.task.id.clone()),
            limit: Some(50),
            ..RunListParams::default()
        })?;
        // One that a restart carried on was briefed when the first of them began.
        let began = |r: &Run| {
            let mut first = r;
            while let Some(before) = first.resumed_from.as_deref()
                && let Some(r) = runs.items.iter().find(|o| o.id == before)
            {
                first = r;
            }
            first.created_at.as_str() < at
        };
        found.extend(
            runs.items
                .iter()
                .filter(|r| {
                    matches!(r.role, RunRole::Worker | RunRole::Leader)
                        && r.trial_id.is_none()
                        && r.state.is_live()
                        && began(r)
                })
                .cloned(),
        );
    }
    Ok(found)
}

#[cfg(test)]
#[path = "redecided_tests.rs"]
mod tests;
