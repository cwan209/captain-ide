//! What the person wrote to a leader and then stopped it before it read. It went to Quoll, which
//! started another leader at once, though the person had just stopped the work (real-Claude test,
//! 12/24). It waits in the run's directory for when the person lets the leader go on, or writes to
//! it: that resumes the run. A new leader started in its place gets it too. A leader that crashed still leaves its messages to Quoll, and so does
//! one of an approved plan: its subtasks are at work, and someone has to lead them.

use std::path::PathBuf;

use captain_adapters::Origin;
use captain_core::{Run, RunListParams, RunRole, TaskPhase};

use super::{Runs, STOPPED_BY_PERSON, lock};
use crate::files::write_private_json;
use crate::run_control::StartRunRequest;
use crate::runtime::private_dir;

const FILE: &str = "held.json";

/// The note a resumed leader starts with, after what it had not read.
fn with_held(held: &[String], note: &str) -> String {
    if held.is_empty() {
        return note.to_owned();
    }
    format!(
        "[capi] The person stopped you before you had read this from them:\n\n{}\n\nNow you go on:\n\n{note}",
        held.join("\n\n")
    )
}

/// The brief of a new leader, with what the one it replaces had not read.
fn brief_with_held(brief: &str, held: &[String]) -> String {
    format!(
        "{brief}\n\n## From the person\n\nThey wrote this to the leader before you and stopped it before it had read it:\n\n{}",
        held.join("\n\n")
    )
}

impl Runs {
    /// The person asked to stop this run (`run.stop` as the user).
    pub fn note_stopped_by_person(&self, r: &str) {
        // They may name it by the start of its id.
        if let Ok(run) = self.get(r) {
            lock(&self.st).stopped_by_person.insert(run.id);
        }
    }

    pub fn stopped_by_person(&self, run_id: &str) -> bool {
        lock(&self.st).stopped_by_person.contains(run_id)
            // Before the daemon was started again.
            || self
                .get(run_id)
                .is_ok_and(|r| r.last_signal.as_deref() == Some(STOPPED_BY_PERSON))
    }

    /// Keeps `text` for the leader `run_id` if the person stopped it while it wrote the plan. False:
    /// someone else has to hear of it.
    pub fn keep_for_go_on(&self, run_id: &str, text: &str, origin: Origin) -> bool {
        if origin != Origin::User || !self.stopped_by_person(run_id) {
            return false;
        }
        let theirs = self.get(run_id).is_ok_and(|run| {
            run.role == RunRole::Leader
                && !self.has_new_leader(&run)
                && self
                    .answers_for(&run)
                    .is_ok_and(|t| t.is_some_and(|t| t.phase == TaskPhase::Draft))
        });
        if !theirs {
            return false;
        }
        let mut held = self.held(run_id);
        held.push(text.to_owned());
        let written = private_dir(&self.sup.run_dir(run_id))
            .map_err(|e| e.to_string())
            // Whole or not at all: a full disk must not take those kept before with it.
            .and_then(|()| {
                write_private_json(&self.held_file(run_id), &held).map_err(|e| e.to_string())
            });
        match written {
            Ok(()) => {
                tracing::info!(run_id, "a message waits until its leader goes on");
                true
            }
            Err(error) => {
                tracing::warn!(
                    run_id,
                    error,
                    "could not keep a message of a stopped leader"
                );
                false
            }
        }
    }

    /// A new leader is at work on its task: that one is told, or Quoll.
    fn has_new_leader(&self, run: &Run) -> bool {
        let live = self.list(&RunListParams {
            task_id: run.task_id.clone(),
            live: Some(true),
            ..RunListParams::default()
        });
        live.is_ok_and(|l| (l.items.iter()).any(|r| r.role == RunRole::Leader && r.id != run.id))
    }

    fn held_file(&self, run_id: &str) -> PathBuf {
        self.sup.run_dir(run_id).join(FILE)
    }

    fn held(&self, run_id: &str) -> Vec<String> {
        let Ok(text) = std::fs::read(self.held_file(run_id)) else {
            return Vec::new();
        };
        serde_json::from_slice(&text)
            .inspect_err(|e| tracing::warn!(run_id, error = %e, "held messages cannot be read"))
            .unwrap_or_default()
    }

    /// `note` for the run that goes on for `run_id`, with what that one had not read.
    pub(super) fn note_with_held(&self, run_id: &str, note: &str) -> String {
        with_held(&self.held(run_id), note)
    }

    /// Puts what earlier leaders of the task had not read into the brief of a new one. The runs it
    /// came from: theirs is passed on once the new one has started.
    pub(super) fn add_held(&self, req: &mut StartRunRequest) -> Vec<String> {
        if req.role != RunRole::Leader || req.resume.is_some() || req.trial.is_some() {
            return Vec::new();
        }
        let runs = self.list(&RunListParams {
            task_id: req.task_id.clone(),
            ..RunListParams::default()
        });
        let (mut from, mut held) = (Vec::new(), Vec::new());
        // Oldest first, as they were written.
        for run in runs.map(|p| p.items).unwrap_or_default().iter().rev() {
            let theirs = self.held(&run.id);
            if !theirs.is_empty() {
                from.push(run.id.clone());
                held.extend(theirs);
            }
        }
        if !held.is_empty() {
            req.brief = brief_with_held(&req.brief, &held);
        }
        from
    }

    /// The run that goes on has them.
    pub(super) fn held_passed_on(&self, run_id: &str) {
        let _ = std::fs::remove_file(self.held_file(run_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_it_had_not_read_comes_before_the_new_message() {
        assert_eq!(with_held(&[], "go on"), "go on");
        let note = with_held(&["use ZEBRA".to_owned(), "and tests".to_owned()], "go on");
        let at = |s: &str| note.find(s).unwrap();
        assert!(at("use ZEBRA") < at("and tests") && at("and tests") < at("go on"));
    }
}
