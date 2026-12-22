//! An agent program that ends right after it was started, before its first turn: Claude is too old
//! for Captain's arguments, or crashes (exploratory test U17, 12/22). The task sat in todo with no
//! card, and only the run's exit code showed it.
//!
//! The next start would most likely end the same way, so there is one card for all of it and
//! Captain starts nothing else until an agent works again. What did not get to work then starts by
//! itself: a run that ended like this has not taken its task.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use captain_core::{Ask, AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole};
use captain_protocol::CaptainError;

use super::Runs;
use crate::run_control::short_id;
use crate::supervisor::ExitInfo;
use crate::supervisor::backend::{Backend, MuxBackend};

/// The last signal of a run that ended before its first turn.
pub const ENDED_AT_START: &str = "process:exit_at_start";

/// How the card starts: how the daemon finds its own again, and what the desktop app reads.
const LEAD: &str = "Claude ended right after it started ";

/// Of the end of the run's log, enough for an error and the screen around it.
const LOG_TAIL: u64 = 16 * 1024;
const MAX_WORDS: usize = 300;

/// Whether the run ended before it did anything.
#[must_use]
pub fn never_worked(run: &Run) -> bool {
    run.last_signal.as_deref() == Some(ENDED_AT_START)
}

fn is_ours(a: &Ask) -> bool {
    a.kind == AskKind::Stuck && a.author == "system" && a.body.starts_with(LEAD)
}

/// The last line the program printed.
fn last_words(log: &Path) -> Option<String> {
    let mut f = std::fs::File::open(log).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).ok()?;
    // Wide, so that a long line stays one.
    let mut screen = MuxBackend.screen(500, 50, 0);
    screen.write(&bytes);
    let text = screen.text(50);
    let line = text.lines().rev().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(MAX_WORDS).collect())
}

impl Runs {
    fn early_exit_cards(&self) -> Result<Vec<Ask>, CaptainError> {
        let mut open = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some("user".into()),
                    limit: Some(1000),
                    ..AskListParams::default()
                })
            })?
            .items;
        open.retain(is_ours);
        Ok(open)
    }

    /// Whether agents end as soon as they start, and the person has been told and not said to
    /// go on (by closing the card).
    #[must_use]
    pub fn starts_held(&self) -> bool {
        self.early_exit_cards().is_ok_and(|open| !open.is_empty())
    }

    pub(super) fn on_early_exit(&self, run: &Run, info: ExitInfo) {
        // A trial's table shows a variant that failed.
        if run.trial_id.is_some() {
            return;
        }
        match self.early_exit_cards() {
            Ok(open) if open.is_empty() => {}
            Ok(_) => return,
            Err(e) => tracing::warn!(error = %e, "could not look for the card of an early exit"),
        }
        let title = run.task_id.as_deref().and_then(|id| {
            let got = self.store.query(|c| c.task_get(id)).ok()?;
            Some(got.task.task.title)
        });
        let on = title.map_or_else(
            || "for Captain itself".to_owned(),
            |t| format!("on \"{t}\""),
        );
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
        let next = match (&run.task_id, run.role) {
            (Some(id), RunRole::Worker) => {
                format!("start the task again (`capi run start {}`)", short_id(id))
            }
            (Some(_), _) => "close this card".to_owned(),
            (None, _) => "send Captain a message".to_owned(),
        };
        let p = CreateAskParams {
            // Not on the run: its cards close when it ends, and it has.
            body: format!(
                "{LEAD}{on} ({how}), before it did anything.\n{words}\nCaptain starts no other agent until this works. Fix it (`capi doctor` checks Claude), then {next}."
            ),
            task_id: run.task_id.clone(),
            kind: Some(AskKind::Stuck),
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

    /// An agent works, or a new daemon tries again: starts are no longer held.
    pub(super) fn close_early_exit(&self, why: &str) {
        for a in self.early_exit_cards().unwrap_or_default() {
            self.dismiss(&a.id, why);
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
        std::fs::write(&log, "").unwrap();
        assert_eq!(last_words(&log), None);
        assert_eq!(last_words(&d.path().join("none")), None);
    }
}
