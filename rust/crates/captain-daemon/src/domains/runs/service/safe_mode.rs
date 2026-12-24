//! Runs a daemon in safe mode found interrupted and did not resume. They are kept on disk
//! (`left-in-safe-mode.json`), so that the restart its cards ask for resumes them (§7.5): by then
//! their rows are `interrupted` like any old run's, and nothing else says they still wait.
//! Those a start could not bring up are kept here too (`not_started.rs`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use captain_core::{AskKind, AskListParams, AskState, Run, RunListParams, RunState};
use captain_protocol::AskReason;
use serde::{Deserialize, Serialize};

use super::{InterruptedRun, RecoveryReport, Runs};
use crate::files::write_private_json;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Left {
    pub run_id: String,
    pub was: RunState,
    /// Something it had started in the background was killed with it.
    #[serde(default)]
    pub killed_children: bool,
    /// The card of a run that could not be started; none for one that safe mode left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

fn path_in(home: &Path) -> PathBuf {
    home.join("left-in-safe-mode.json")
}

fn load(home: &Path) -> Vec<Left> {
    let Ok(b) = std::fs::read(path_in(home)) else {
        return Vec::new();
    };
    serde_json::from_slice(&b)
        .inspect_err(|e| tracing::warn!(error = %e, "left-in-safe-mode.json unreadable; ignored"))
        .unwrap_or_default()
}

impl Runs {
    /// Safe mode resumes nothing: each run gets a card and waits for a normal start.
    pub(super) fn leave_for_later(
        &self,
        items: Vec<InterruptedRun>,
        killed_children: &HashSet<String>,
    ) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        if items.is_empty() {
            return report;
        }
        self.leave(
            items
                .iter()
                .map(|i| Left {
                    run_id: i.run.run.id.clone(),
                    was: i.was,
                    killed_children: killed_children.contains(&i.run.run.id),
                    card: None,
                })
                .collect(),
        );
        for InterruptedRun { run, was } in items {
            let run = run.run;
            self.close_dead_dialogs(&run.id);
            self.card(
                &run,
                AskKind::Interrupted,
                AskReason::SafeMode,
                format!("Run {} was {was} when the Captain daemon stopped. Captain is in safe mode after repeated crashes and resumed nothing. Once the cause is fixed, restart it with `capi daemon restart`: the run then carries on.", run.id),
                Vec::new(),
            );
            report.asked.push(run.id);
        }
        report
    }

    /// Keeps `more` for the next start, after what an earlier daemon left that still waits.
    pub(super) fn leave(&self, more: Vec<Left>) {
        let mut left = load(&self.opts.home);
        left.extend(more);
        if let Err(e) = write_private_json(&path_in(&self.opts.home), &left) {
            tracing::error!(error = %e, "could not save the runs to resume at the next start");
        }
    }

    /// What earlier daemons left, for this one to resume. Their cards close: they said to
    /// restart, and that has happened. [`Runs::forget_left`] once it is done, with the number of
    /// entries, the second value.
    pub(super) fn left_over(
        &self,
        killed_children: &mut HashSet<String>,
    ) -> (Vec<InterruptedRun>, usize) {
        let mut out = Vec::new();
        let left = load(&self.opts.home);
        let n = left.len();
        for l in left {
            let Ok(run) = self.record(&l.run_id) else {
                continue;
            };
            let wanted = l.card.as_deref().is_none_or(|c| self.still_waits(c));
            self.close_safe_mode_cards(&run.run);
            // This start may be the second try, after a crash halfway through the first.
            if !wanted || !run.run.state.is_terminal() || self.replaced(&run.run) {
                continue;
            }
            if l.killed_children {
                killed_children.insert(l.run_id);
            }
            out.push(InterruptedRun { run, was: l.was });
        }
        (out, n)
    }

    /// Drops the first `n` entries; what this start left itself comes after them.
    pub(super) fn forget_left(&self, n: usize) {
        let new = load(&self.opts.home)
            .into_iter()
            .skip(n)
            .collect::<Vec<_>>();
        if !new.is_empty() {
            if let Err(e) = write_private_json(&path_in(&self.opts.home), &new) {
                tracing::error!(error = %e, "could not save the runs to resume at the next start");
            }
            return;
        }
        if let Err(e) = std::fs::remove_file(path_in(&self.opts.home))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(error = %e, "left-in-safe-mode.json not removed");
        }
    }

    /// Whether a newer run does this one's work.
    fn replaced(&self, run: &Run) -> bool {
        let Some(task_id) = run.task_id.clone() else {
            return false;
        };
        self.list(&RunListParams {
            task_id: Some(task_id),
            limit: Some(200),
            ..RunListParams::default()
        })
        .is_ok_and(|p| {
            p.items
                .iter()
                .any(|r| r.id > run.id && r.role == run.role && r.purpose == run.purpose)
        })
    }

    fn close_safe_mode_cards(&self, run: &Run) {
        let open = self
            .store
            .query(|c| {
                c.ask_all(&AskListParams {
                    task_id: run.task_id.clone(),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })
            .unwrap_or_default();
        for a in open {
            if a.kind == AskKind::Interrupted
                && a.run_id.as_deref() == Some(run.id.as_str())
                && (a.is_for(AskReason::SafeMode)
                    // From before cards had a reason.
                    || (a.reason.is_none() && a.body.contains("Captain is in safe mode")))
            {
                self.dismiss(&a.id, "Captain restarted and left safe mode");
            }
        }
    }
}
