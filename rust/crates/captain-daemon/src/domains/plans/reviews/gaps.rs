//! What a leader's plan still lacks when it is submitted. The guide alone did not get leaders to
//! write it (Luke 12/24: the page starts with the tasks, "没有介绍，没有画图"), so the submit is
//! refused with one list of all of it, and the leader completes the plan in the same turn. A rule
//! is a function that returns sentences for that list.

use std::sync::PoisonError;

use captain_core::Core;
use captain_core::domains::plans::{PlanOpening, PlanPicture};
use captain_core::domains::tasks::TaskTreeParams;
use captain_protocol::{CaptainError, ErrorCode};

use super::briefs::hard_to_read;
use super::pages::{has_mockup, not_shown, unheld};
use super::{PlanReviews, is_live_node};
use crate::domains::plans::levels::{one_at_a_time, one_by_one, too_wide};
use crate::run_control::short_id;

/// Refused this often, a plan goes to the person as it is: better one with a gap than a leader
/// that never gets through.
const MOST_REFUSALS: u32 = 2;

/// What a leader hears with the last refusal of a plan that is only too wide. A person had sent a
/// plan back for a flat one; its leader made it flat, was refused twice and gave up, not knowing
/// that the next submit goes through (real Claude, 12/24).
const AS_ASKED: &str = "If the person asked for it this way, leave the tasks as they are and submit again with a note that says so: that submit goes through.";

/// A submit this soon after a refusal was sent without reading it: leaders wrote `capi plan submit …
/// || capi plan submit …` in one go (real Claude, 12/24). It hears the same again.
const UNREAD_MS: i64 = 3_000;

/// What a tree's leader was refused so far.
#[derive(Debug, Default)]
pub(super) struct Told {
    times: u32,
    at_ms: i64,
}

/// From this many subtasks on, the person needs an introduction to find their way.
const NEEDS_OPENING: usize = 3;

/// What keeps a plan from the person, one sentence each.
#[derive(Debug, Default)]
pub(super) struct Gaps {
    /// What the person needs to read the plan.
    opening: Vec<String>,
    /// Tasks that the person cannot read easily.
    briefs: Vec<String>,
    /// Pages that the person would approve without having seen them.
    pages: Vec<String>,
    /// Levels with too many tasks.
    wide: Vec<String>,
    /// Worth a second look and maybe right: said with the first refusal, and never to the person.
    look: Vec<String>,
}

impl Gaps {
    pub(super) fn all(&self) -> Vec<String> {
        [
            &self.opening,
            &self.pages,
            &self.briefs,
            &self.wide,
            &self.look,
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect()
    }
}

pub(super) fn find(c: &Core, root_id: &str) -> Result<Gaps, CaptainError> {
    Ok(Gaps {
        opening: no_opening(c, root_id)?,
        pages: not_shown(c, root_id)?,
        briefs: hard_to_read(c, root_id)?,
        wide: too_wide(c, root_id)?,
        look: [
            one_by_one(c, root_id)?,
            one_at_a_time(c, root_id)?,
            unheld(c, root_id)?,
        ]
        .concat(),
    })
}

fn no_opening(c: &Core, root_id: &str) -> Result<Vec<String>, CaptainError> {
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
    Ok(opening(
        parts.and_then(|p| p.opening).as_ref(),
        has_mockup(c, root_id)?,
    ))
}

/// `mockup`: the plan shows its pages, which says more than a drawing of today and after.
fn opening(o: Option<&PlanOpening>, mockup: bool) -> Vec<String> {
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
    if drawings.is_empty() && !mockup {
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

/// The kinds the desktop app draws (`captain-desktop` `ui/diagram`); others show as code.
pub(super) fn drawable(drawing: &str) -> bool {
    let first = drawing
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"));
    first.is_some_and(|l| {
        let word = l.split([' ', ';']).next().unwrap_or(l);
        matches!(
            word,
            "flowchart" | "graph" | "sequenceDiagram" | "erDiagram"
        )
    })
}

/// The submitter's note, which says so when the plan reaches the person with gaps.
pub(super) fn noted(note: Option<&str>, gaps: &Gaps) -> Option<String> {
    let mut said: Vec<&str> = note
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .into_iter()
        .collect();
    if !gaps.opening.is_empty() {
        said.push("This plan is not complete: its leader left out what helps you to read it.");
    }
    if !gaps.pages.is_empty() {
        said.push(
            "This plan makes or changes pages, and its leader did not show you how they will look.",
        );
    }
    if !gaps.wide.is_empty() {
        said.push("This plan has more than four tasks side by side, in no groups.");
    }
    (!said.is_empty()).then(|| said.join("\n\n"))
}

impl PlanReviews {
    /// The person approved the plan or sent it back: the next one is held to the rules again.
    pub(super) fn forget_gaps(&self, root_id: &str) {
        self.told_gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(root_id);
    }

    /// Refuses the submit while the plan has gaps, [`MOST_REFUSALS`] times. Only too wide after the
    /// person sent it back, once: they may have asked for just that.
    pub(super) fn refuse_gaps(&self, root_id: &str, gaps: &Gaps) -> Result<(), CaptainError> {
        let only_wide = [&gaps.opening, &gaps.pages, &gaps.briefs]
            .into_iter()
            .all(Vec::is_empty)
            && !gaps.wide.is_empty();
        let most = if only_wide && self.sent_backs(root_id) > 0 {
            1
        } else {
            MOST_REFUSALS
        };
        let mut told = self
            .told_gaps
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let told = told.entry(root_id.to_owned()).or_default();
        let now = self.rt.clock.now_ms();
        let unread = told.times > 0 && now - told.at_ms < UNREAD_MS;
        let read = told.times - u32::from(unread);
        let mut left = [&gaps.opening[..], &gaps.pages, &gaps.briefs, &gaps.wide].concat();
        if read == 0 {
            left.extend_from_slice(&gaps.look);
        }
        // The count stays: a plan that is taken now was looked at, and is not held up for the same
        // when its leader submits it again after the plan check.
        if left.is_empty() {
            return Ok(());
        }
        if read >= most {
            tracing::warn!(
                task = root_id,
                gaps = left.len(),
                "a plan with gaps goes to the person"
            );
            return Ok(());
        }
        if !unread {
            *told = Told {
                times: read + 1,
                at_ms: now,
            };
        }
        if only_wide && read + 1 == most {
            left.push(AS_ASKED.to_owned());
        }
        let id = short_id(root_id);
        Err(CaptainError::new(
            ErrorCode::Validation,
            format!(
                "the person has not seen the plan {id} yet, this comes first:\n{}",
                list(&left)
            ),
        )
        .with_hint(format!(
            "do all of it in one go, then submit again. What belongs in the plan's JSON (step 3 of your brief): keep the rest and write it with capi plan write {id} --parts-file <JSON file> --expect-version <v from capi plan show {id} --json>"
        )))
    }
}

fn list(gaps: &[String]) -> String {
    let lines: Vec<String> = (gaps.iter().enumerate())
        .map(|(i, g)| format!("{}. {g}", i + 1))
        .collect();
    lines.join("\n")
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
        assert_eq!(opening(None, false).len(), 1);
        let mut o = PlanOpening {
            problem: "x".into(),
            ..PlanOpening::default()
        };
        assert_eq!(opening(Some(&o), false).len(), 4);
        o.today = Some(picture(None));
        o.approach = Some("x".into());
        o.after = Some(picture(None));
        let left = opening(Some(&o), false);
        assert_eq!(left.len(), 1);
        assert!(left[0].starts_with("a drawing:"));
        assert!(opening(Some(&o), true).is_empty());
        o.after = Some(picture(Some("%% new\nflowchart LR\n a --> b")));
        assert!(opening(Some(&o), false).is_empty());
        o.today = Some(picture(Some("mindmap\n  root")));
        assert_eq!(opening(Some(&o), false).len(), 1);
    }
}
