//! An agent program that ends right after it was started, before its first turn: Claude is too old
//! for Captain's arguments, or crashes (exploratory test U17, 12/22). The task sat in todo with no
//! card, and only the run's exit code showed it.
//!
//! A run that ended like this has not taken its task, so the scheduler starts the task again:
//! `start_again.rs` says when. The person gets one card once it is more than a passing failure, or
//! when nothing but they would start it again.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use captain_adapters::pick;
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole, TaskPhase,
};
use captain_protocol::{AskReason, CaptainError};

use super::start_again::Tell;
use super::{Runs, lock};
use crate::run_control::short_id;
use crate::supervisor::ExitInfo;
use crate::supervisor::backend::{Backend, MuxBackend};

/// The last signal of a run that ended before its first turn.
pub const ENDED_AT_START: &str = "process:exit_at_start";

/// How the card starts: what the desktop app reads, and how a card from before 1.50.0 is known.
const LEAD: &str = "Claude ended right after it started ";
/// The same after the name of the agent, which need not be Claude.
const ENDED: &str = "ended right after it started";
/// What only the card says that stops every other start.
const HELD: &str = "Quoll starts no other agent";

/// Claude Code refuses what it does not know: Captain's arguments before 2.1.200 or so, one of its
/// hooks before 2.1.339 (exploratory I98, 12/23).
pub(super) const TOO_OLD: &str =
    "This Claude Code is most likely too old for Quoll: update it (`claude update`).";

/// Of the end of the run's log, enough for an error and the screen around it.
const LOG_TAIL: u64 = 16 * 1024;
const MAX_WORDS: usize = 300;

/// Whether the run ended before it did anything.
#[must_use]
pub fn never_worked(run: &Run) -> bool {
    run.last_signal.as_deref() == Some(ENDED_AT_START)
}

fn is_ours(a: &Ask) -> bool {
    a.is_card(AskReason::EndedAtStart, LEAD)
}

/// What the program said last: its last line about an error, else its last line.
pub(super) fn last_words(log: &Path) -> Option<String> {
    let text = end_of_log(log)?;
    let lines = || text.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    // A crash prints its error first and a stack and a version after it.
    let line = lines()
        .find(|l| l.to_ascii_lowercase().contains("error"))
        .or_else(|| lines().next())?;
    Some(line.chars().take(MAX_WORDS).collect())
}

/// The screen the program left at the end of its log.
pub(super) fn end_of_log(log: &Path) -> Option<String> {
    let mut f = std::fs::File::open(log).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    // Wide, so that a long line stays one.
    let mut screen = MuxBackend.screen(500, 50, 0);
    screen.write(&bytes);
    Some(screen.text(50))
}

impl Runs {
    fn early_exit_cards(&self) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })?;
        open.retain(is_ours);
        Ok(open)
    }

    /// The person closed the card that holds the other starts: go on.
    pub fn release_starts(&self) {
        if lock(&self.start_again).is_held()
            && self.early_exit_cards().is_ok_and(|open| open.is_empty())
        {
            lock(&self.start_again).reset();
        }
    }

    /// Whether no agent may start for now: on the task, or without one on any.
    #[must_use]
    pub fn start_waits(&self, task: Option<&str>) -> bool {
        self.rt.disk.is_low()
            || self.is_limited()
            || lock(&self.start_again).waits(task, Instant::now())
    }

    /// Whether only one start is to be tried for now.
    #[must_use]
    pub fn starts_one(&self) -> bool {
        lock(&self.start_again).is_held()
    }

    /// When a start that waits may be tried again.
    #[must_use]
    pub fn next_start(&self) -> Option<Instant> {
        lock(&self.start_again).next(Instant::now())
    }

    /// Whether the scheduler starts the run's task again by itself.
    fn starts_again(&self, run: &Run) -> bool {
        let Some(id) = &run.task_id else { return false };
        self.opts.scheduled
            && match run.role {
                RunRole::Leader => true,
                RunRole::Worker => self
                    .store
                    .query(|c| c.task_get(id))
                    .is_ok_and(|t| t.task.task.phase == TaskPhase::Approved),
                RunRole::Verifier | RunRole::Captain => false,
            }
    }

    pub(super) fn on_early_exit(&self, run: &Run, info: ExitInfo) {
        // A trial's table shows a variant that failed.
        if run.trial_id.is_some() {
            return;
        }
        let task = run.task_id.as_deref().unwrap_or_default();
        let mut tell = lock(&self.start_again).failed(task, Instant::now());
        tracing::warn!(run_id = run.id, ?tell, "an agent ended at its start");
        let again = self.starts_again(run);
        if tell == Tell::Nothing && !again {
            tell = Tell::Alone;
        }
        // A verifier's end has a card of its own, on the check.
        if tell == Tell::Nothing || (tell == Tell::Alone && run.role == RunRole::Verifier) {
            return;
        }
        match self.early_exit_cards() {
            Ok(open) => {
                let held = |a: &Ask| a.text().contains(HELD);
                if open
                    .iter()
                    .any(|a| held(a) || (tell == Tell::Alone && a.task_id == run.task_id))
                {
                    return;
                }
                if tell == Tell::Held {
                    for a in open {
                        self.dismiss(&a.id, "another task's agent ended the same way");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "could not look for the card of an early exit"),
        }
        let title = run.task_id.as_deref().and_then(|id| {
            let got = self.store.query(|c| c.task_get(id)).ok()?;
            Some(got.task.task.title)
        });
        let on = title.map_or_else(|| "for Quoll itself".to_owned(), |t| format!("on \"{t}\""));
        let how = match (info.exit_code, info.signal) {
            (_, Some(s)) if s != 0 => format!("signal {s}"),
            (Some(c), _) => format!("exit code {c}"),
            _ => "no exit code".to_owned(),
        };
        let words = self.log_path(&run.id).ok().and_then(|p| last_words(&p));
        let words = words.map_or_else(
            || "It printed nothing.".to_owned(),
            |w| format!("Its last words: {w}"),
        );
        let old = if words.contains("unknown option") {
            format!("\n{TOO_OLD}")
        } else {
            String::new()
        };
        let agent = pick::called(&run.adapter);
        let next = match &run.task_id {
            _ if tell == Tell::Held => format!(
                "Agents on two tasks in a row ended like this. {HELD} until one works; now and then it tries one again. Fix it (`capi doctor` checks {agent}), then close this card to go on at once."
            ),
            _ if again => format!(
                "Quoll tries it again by itself, after longer and longer pauses; other tasks go on. `capi doctor` checks {agent}."
            ),
            Some(id) => format!(
                "Fix it (`capi doctor` checks {agent}), then start the task again (`capi run start {}`).",
                short_id(id)
            ),
            None => format!("Fix it (`capi doctor` checks {agent}), then send Quoll a message."),
        };
        let p = CreateAskParams {
            // Not on the run: its cards close when it ends, and it has.
            body: format!(
                "{agent} {ENDED} {on} ({how}), before it did anything.\n{words}\n{next}{old}"
            ),
            task_id: run.task_id.clone(),
            kind: Some(AskKind::Stuck),
            reason: Some(AskReason::EndedAtStart),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            tracing::error!(run_id = run.id, error = %e, "could not tell that an agent ended at its start");
        }
    }

    /// An agent works: the cards about its task are over, and so is the one that holds the others.
    pub(super) fn agent_works(&self, run: &Run) {
        lock(&self.start_again).works(run.task_id.as_deref().unwrap_or_default());
        for a in self.early_exit_cards().unwrap_or_default() {
            if a.task_id == run.task_id || a.text().contains(HELD) {
                self.dismiss(&a.id, "an agent works again");
            }
        }
    }

    /// A new daemon tries them all again.
    pub(super) fn close_early_exits(&self) {
        for a in self.early_exit_cards().unwrap_or_default() {
            self.dismiss(&a.id, "Quoll restarted: trying again");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::last_words;

    #[test]
    fn the_last_line_without_its_colours() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("output.log");
        let option = "x".repeat(200);
        std::fs::write(
            &log,
            format!("starting\r\n\x1b[31merror: unknown option {option}\x1b[0m\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(
            last_words(&log),
            Some(format!("error: unknown option {option}"))
        );
        std::fs::write(
            &log,
            "Error: no such file\r\n    at main\r\nNode.js v22\r\n",
        )
        .unwrap();
        assert_eq!(last_words(&log), Some("Error: no such file".into()));
        std::fs::write(&log, "").unwrap();
        assert_eq!(last_words(&log), None);
        assert_eq!(last_words(&d.path().join("none")), None);
    }
}
