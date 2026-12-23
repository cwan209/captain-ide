//! An idle agent with nothing to act on is resumed after a daemon restart without a message: its
//! session waits at its prompt as it did before. Told to "continue", each one spent a turn finding
//! out there was nothing to do, at every restart (v0.3.2 check: 50 turns, $2.38).
//!
//! The processes of all resumed agents start one after another once the daemon is ready, so the
//! person need not wait for them: twelve that were at work kept the app shut for 14 s (exploratory
//! 12/23). So do those of the runs a stop kept from starting (`never_started.rs`).

use captain_core::{AskKind, Run, RunRole, RunState, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::resume_again::Again;
use super::start::Prepared;
use super::{Runs, lock};
use crate::clock::{iso_from_ms, ms_from_iso};
use crate::domains::scheduler::handover_told::{self, Told};
use crate::runtime::{Phase, private_dir};

/// A run whose row is there and whose process waits for the daemon to be ready.
pub(super) struct Later {
    pub prepared: Prepared,
    pub again: Again,
    /// What it was doing when the last daemon stopped, for the person.
    pub was: RunState,
}

impl Runs {
    /// Between turns when the daemon stopped: `idle`, or resumed quietly and not up again yet. Only
    /// a quiet resume leaves a turn's end in the directory of a run that has had no session.
    pub(super) fn was_idle(&self, run_id: &str, was: RunState) -> bool {
        match was {
            RunState::Idle => true,
            RunState::Queued | RunState::Starting => self.last_turn_end(run_id).is_some(),
            _ => false,
        }
    }

    /// A worker that handed its task over waits for the verdict. Told to continue, it handed the
    /// same work over again, also when the verdict had just made it done, and that was checked
    /// again (12/22).
    pub(super) fn handed_over(run: &Run, task: Option<&Task>) -> bool {
        run.role == RunRole::Worker && task.is_some_and(|t| t.intent == TaskIntent::Verify)
    }

    /// A worker that stopped without handing over, after its reminder, or that asked something:
    /// whoever knows of it has the next word. Told to continue, it only stopped once more.
    pub(super) fn waits_for_word(&self, run: &Run) -> bool {
        if run.role != RunRole::Worker {
            return false;
        }
        if handover_told::read(&self.sup.run_dir(&run.id)) == Told::Reported {
            return true;
        }
        run.task_id.as_deref().is_some_and(|t| {
            self.store
                .query(|c| handover_told::has_open_question(c, run, t))
                .unwrap_or(false)
        })
    }

    /// A leader whose last turn saw everything there is. When that turn ended must be known.
    pub(super) fn nothing_to_act_on(&self, run: &Run) -> bool {
        if run.role != RunRole::Leader || run.task_id.is_none() {
            return false;
        }
        let Some(end) = self.last_turn_end(&run.id).and_then(|at| ms_from_iso(&at)) else {
            return false;
        };
        // News waits this long before it is sent, so what came right before the turn's end may
        // have died with the daemon, unsent.
        let settle = i64::try_from(self.opts.news_settle.as_millis()).unwrap_or(0);
        let since = iso_from_ms(end - settle);
        self.store
            .query(|c| c.leader_has_news(run, &since))
            .is_ok_and(|news| !news)
    }

    /// The new run has seen what the old one had, up to now: the next restart looks from here.
    pub(super) fn note_quiet_resume(&self, run_id: &str, checked: &str) {
        // 0700 from the start: Claude refuses its inbox in a directory others can enter, and exits.
        if let Err(e) = private_dir(&self.sup.run_dir(run_id)) {
            tracing::warn!(run_id, error = %e, "run directory not made");
        }
        self.note_turn_end(run_id, false, checked);
    }

    /// Launches a run that carries on an earlier one's session. `again`: should it end at once.
    pub(super) async fn launch_resumed(
        &self,
        p: Prepared,
        again: Again,
    ) -> Result<Run, CaptainError> {
        let id = p.run.id.clone();
        if p.run.resumed_from.is_some() {
            // It ran under an earlier daemon: missing now, it is being replaced (12/23).
            self.program_ran(&p.plan.file);
            let deadline = self.rt.clock.now_ms() + self.opts.resume_grace_ms;
            lock(&self.st)
                .resuming
                .insert(id.clone(), (deadline, again));
        }
        let launched = self.launch(p, true).await;
        if launched.is_err() {
            lock(&self.st).resuming.remove(&id);
        }
        launched
    }

    /// Starts the processes of `runs`, one at a time, once the daemon serves: an agent's first
    /// `capi` command fails before that.
    pub(super) fn start_when_ready(&self, runs: Vec<Later>) {
        let Some(me) = self.me().filter(|_| !runs.is_empty()) else {
            return;
        };
        tokio::spawn(async move {
            let mut phase = me.rt.watch_phase();
            let _ = phase.wait_for(|p| *p != Phase::Starting).await;
            for Later {
                prepared,
                again,
                was,
            } in runs
            {
                let run = prepared.run.clone();
                me.enter_gate(&run.id).await;
                // Stopping: the row stays queued, and the next daemon resumes it.
                if me.rt.shutdown.is_cancelled() {
                    me.started(&run.id, false);
                    return;
                }
                // Stopped while it waited (its task was finished).
                if me
                    .get(&run.id)
                    .map_or(true, |r| r.state != RunState::Queued)
                {
                    me.started(&run.id, false);
                    continue;
                }
                if let Err(e) = me.launch_resumed(prepared, again).await {
                    // Nothing failed: the next daemon starts it, or it was stopped as it came up
                    // (its task was finished).
                    if me.rt.shutdown.is_cancelled() {
                        return;
                    }
                    if me.get(&run.id).is_ok_and(|r| stopped(&r)) {
                        continue;
                    }
                    tracing::error!(run_id = run.id, error = %e, "start after a daemon restart failed");
                    me.ask(
                        &run.id,
                        run.task_id.clone(),
                        AskKind::Interrupted,
                        format!(
                            "Run {} was {was} when the Captain daemon stopped; starting it failed. Start it again.",
                            run.id
                        ),
                        None,
                    );
                    me.reroute_from_leader(&run.id);
                    me.hand_back(&run.id, me.take_queued(&run.id));
                }
            }
        });
    }
}

/// Ended by someone, not by a start that failed (`launch` marks that `spawn_failed`).
fn stopped(run: &Run) -> bool {
    run.state == RunState::Killed && run.last_signal.as_deref() != Some("spawn_failed")
}
