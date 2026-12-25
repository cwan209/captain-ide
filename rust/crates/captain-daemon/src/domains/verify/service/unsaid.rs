//! A verifier that judged everything and left without recording it. Claude's auto mode refused the
//! command on the Mac mini (12/25), and a second verifier walked through the whole site again: five
//! minutes for one line. So the same one is asked for its verdict first, in its own conversation.

use std::path::Path;

use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;

use super::died::{Died, Kept};
use super::{Panel, Verify};
use crate::run_control::{Resume, StartRunRequest};

const NOTE: &str = "[capi] Your turn ended and Quoll has no verdict from you, so your check does not count yet. Quoll started you to record one, and asks you to do it now, also if the command was refused before: that verdict is the whole point of this check. If you have judged every criterion, check nothing again: run `capi verdict record …` as your brief shows it, by itself, without a pipe or another command on the line, with the whole summary: the person sees nothing of what you wrote in your last turn, so put its line for each criterion and its Details in again, and what you did not try. If something is not judged yet, do only that first. If the command is refused again, end your turn: another verifier then checks the work anew.";

impl Panel {
    /// For the panel in which its silent verifier is asked. That one still has its retry.
    pub(super) const fn asks(&self) -> Kept {
        Kept {
            retried: self.retried,
            asked: true,
            pauses: self.pauses,
            since: self.since,
            worded: self.worded,
        }
    }
}

impl Verify {
    /// The verifier to ask, once for each check. Not one that crashed or got nowhere: a new one may
    /// do better. Not one of several either: the others' verdicts would be lost.
    pub(super) fn left_unsaid(&self, flight: &Panel) -> Option<Run> {
        let [id] = flight.runs.as_slice() else {
            return None;
        };
        if flight.asked
            || !flight.silent.contains(id)
            || flight.died != Died::No
            || flight.stood_still.is_some()
        {
            return None;
        }
        let run = self.store.query(|c| c.run_get(id)).ok()?.run;
        let goes_on = run.role == RunRole::Verifier
            && run.session_ref.is_some()
            && Path::new(&run.cwd).is_dir();
        goes_on.then_some(run)
    }

    /// Starts a verifier: `silent` in its own conversation, a new one where that is impossible.
    pub(super) async fn start_or_ask(
        &self,
        silent: Option<&Run>,
        req: StartRunRequest,
    ) -> Result<Run, CaptainError> {
        let rc = self.rt.run_control();
        if let Some(prev) = silent {
            let mut ask = req.clone();
            ask.resume = Some(Resume {
                from: prev.id.clone(),
                note: Some(NOTE.to_owned()),
            });
            match rc.start_run(ask, "system").await {
                Ok(run) => return Ok(run),
                Err(err) => {
                    tracing::warn!(run = prev.id, error = %err, "could not ask a verifier for its verdict; starting a new one");
                }
            }
        }
        rc.start_run(req, "system").await
    }
}

#[cfg(test)]
#[path = "unsaid_tests.rs"]
mod tests;
