//! What a leader's plan still lacks when it is submitted. The guide alone did not get leaders to
//! write it (Luke 12/24: the page starts with the tasks, "没有介绍，没有画图"), so the submit is
//! refused with one list of all of it, and the leader completes the plan in the same turn. A rule
//! is a function that returns sentences for that list.

use std::sync::PoisonError;

use captain_core::Core;
use captain_core::domains::plans::{PlanOpening, PlanPicture};
use captain_core::domains::tasks::TaskTreeParams;
use captain_protocol::{CaptainError, ErrorCode};

use super::{PlanReviews, is_live_node};
use crate::run_control::short_id;

/// Refused this often, a plan goes to the person as it is: better one with a gap than a leader
/// that never gets through.
const MOST_REFUSALS: u32 = 2;

/// From this many subtasks on, the person needs an introduction to find their way.
const NEEDS_OPENING: usize = 3;

/// One sentence for each thing the plan of the tree lacks.
pub(super) fn find(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
    let tree = c.task_tree(&TaskTreeParams {
        root_id: Some(root_id.to_owned()),
        ..TaskTreeParams::default()
    })?;
    let subtasks = tree
        .nodes
        .iter()
        .filter(|n| is_live_node(n) && n.task.id != root_id)
        .count();
    if subtasks < NEEDS_OPENING {
        return Ok(Vec::new());
    }
    let parts = c.plan_get(root_id)?.plan.and_then(|p| p.parts);
    Ok(opening(parts.and_then(|p| p.opening).as_ref()))
}

fn opening(o: Option<&PlanOpening>) -> Vec<String> {
    let Some(o) = o else {
        return vec![
            "`opening` is missing: the person reads it before the tasks, and without it they do not know what the plan is about. Write its `problem`, `today`, `after` and `approach`, with a Mermaid `drawing` in `today` and `after`".into(),
        ];
    };
    let mut out = Vec::new();
    for (missing, what) in [
        (o.today.is_none(), "`opening.today`: how it works now"),
        (
            o.after.is_none(),
            "`opening.after`: how it works once this is done",
        ),
        (
            o.approach.is_none(),
            "`opening.approach`: the parts of the work, their order, and why",
        ),
    ] {
        if missing {
            out.push(what.to_owned());
        }
    }
    let drawings: Vec<&str> = [&o.today, &o.after]
        .into_iter()
        .flatten()
        .filter_map(|p: &PlanPicture| p.drawing.as_deref())
        .collect();
    if drawings.is_empty() {
        out.push(
            "a drawing: `opening.after` needs a Mermaid `drawing`, and `opening.today` too unless there is nothing yet"
                .into(),
        );
    }
    if drawings.iter().any(|d| !drawable(d)) {
        out.push(
            "a drawing the app can show: Mermaid that starts with `flowchart` or `sequenceDiagram`"
                .into(),
        );
    }
    out
}

/// The two kinds the desktop app draws (`captain-desktop` `ui/diagram`); others show as code.
fn drawable(drawing: &str) -> bool {
    let first = drawing
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"));
    first.is_some_and(|l| {
        let word = l.split([' ', ';']).next().unwrap_or(l);
        matches!(word, "flowchart" | "graph" | "sequenceDiagram")
    })
}

/// The submitter's note, which says so when the plan reaches the person with gaps.
pub(super) fn noted(note: Option<&str>, gaps: &[String]) -> Option<String> {
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if gaps.is_empty() {
        return note.map(str::to_owned);
    }
    let warning = "This plan is not complete: its leader left out what helps you to read it.";
    Some(note.map_or_else(|| warning.to_owned(), |n| format!("{n}\n\n{warning}")))
}

impl PlanReviews {
    /// The person approved the plan or sent it back: the next one is held to the rules again.
    pub(super) fn forget_gaps(&self, root_id: &str) {
        self.told_gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(root_id);
    }

    /// Refuses the submit while the plan has gaps, [`MOST_REFUSALS`] times.
    pub(super) fn refuse_gaps(&self, root_id: &str, gaps: &[String]) -> Result<(), CaptainError> {
        let mut told = self
            .told_gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if gaps.is_empty() {
            told.remove(root_id);
            return Ok(());
        }
        let times = told.entry(root_id.to_owned()).or_default();
        if *times >= MOST_REFUSALS {
            tracing::warn!(
                task = root_id,
                gaps = gaps.len(),
                "a plan with gaps goes to the person"
            );
            return Ok(());
        }
        *times += 1;
        let id = short_id(root_id);
        Err(CaptainError::new(
            ErrorCode::Validation,
            format!(
                "the person has not seen the plan {id} yet, it still lacks: {}",
                gaps.join("; ")
            ),
        )
        .with_hint(format!(
            "add all of it to the plan's JSON (step 3 of your brief), keep the rest, write it with capi plan write {id} --parts-file <JSON file> --expect-version <v from capi plan show {id} --json>, then submit again"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(drawing: Option<&str>) -> PlanPicture {
        PlanPicture {
            text: "x".into(),
            drawing: drawing.map(Into::into),
        }
    }

    #[test]
    fn an_opening_needs_every_text_and_a_drawing() {
        assert_eq!(opening(None).len(), 1);
        let mut o = PlanOpening {
            problem: "x".into(),
            ..PlanOpening::default()
        };
        assert_eq!(opening(Some(&o)).len(), 4);
        o.today = Some(picture(None));
        o.approach = Some("x".into());
        o.after = Some(picture(None));
        let left = opening(Some(&o));
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with("a drawing:"));
        o.after = Some(picture(Some("%% new\nflowchart LR\n a --> b")));
        assert!(opening(Some(&o)).is_empty());
        o.today = Some(picture(Some("mindmap\n  root")));
        assert_eq!(opening(Some(&o)).len(), 1);
    }
}
